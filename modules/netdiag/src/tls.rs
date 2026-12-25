//! Fetch a server's leaf certificate. A TLS 1.2 ClientHello makes the server
//! send its certificate in the clear, so no crypto is needed. Servers that
//! only speak TLS 1.3 fall back to `openssl s_client` when it is installed.

use crate::der;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::Duration;

fn client_hello(host: &str) -> Vec<u8> {
    let mut random = [0u8; 32];
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (i, b) in random.iter_mut().enumerate() {
        *b = (t >> ((i % 16) * 8)) as u8 ^ (i as u8).wrapping_mul(37);
    }
    let suites: [u16; 10] = [
        0xc02f, 0xc030, 0xc02b, 0xc02c, 0xcca8, 0xcca9, 0x009c, 0x009d, 0x002f, 0x0035,
    ];
    let mut ext = vec![];
    // server_name
    let h = host.as_bytes();
    let mut sni = vec![0u8];
    sni.extend_from_slice(&(h.len() as u16).to_be_bytes());
    sni.extend_from_slice(h);
    let mut sni_list = (sni.len() as u16).to_be_bytes().to_vec();
    sni_list.extend(sni);
    ext.extend_from_slice(&[0, 0]);
    ext.extend_from_slice(&(sni_list.len() as u16).to_be_bytes());
    ext.extend(sni_list);
    // supported_groups: x25519, secp256r1, secp384r1
    ext.extend_from_slice(&[0, 10, 0, 8, 0, 6, 0, 0x1d, 0, 0x17, 0, 0x18]);
    // ec_point_formats: uncompressed
    ext.extend_from_slice(&[0, 11, 0, 2, 1, 0]);
    // signature_algorithms
    ext.extend_from_slice(&[0, 13, 0, 14, 0, 12, 4, 1, 5, 1, 6, 1, 4, 3, 5, 3, 8, 4]);

    let mut body = vec![3, 3];
    body.extend_from_slice(&random);
    body.push(0);
    body.extend_from_slice(&((suites.len() * 2) as u16).to_be_bytes());
    for s in suites {
        body.extend_from_slice(&s.to_be_bytes());
    }
    body.extend_from_slice(&[1, 0]);
    body.extend_from_slice(&(ext.len() as u16).to_be_bytes());
    body.extend(ext);

    let mut hs = vec![1, 0, (body.len() >> 8) as u8, body.len() as u8];
    hs.extend(body);
    let mut rec = vec![22, 3, 1];
    rec.extend_from_slice(&(hs.len() as u16).to_be_bytes());
    rec.extend(hs);
    rec
}

/// Pull the leaf certificate (DER) out of a Certificate handshake message body.
pub fn leaf_from_certificate_msg(body: &[u8]) -> Option<Vec<u8>> {
    // 3-byte list length, then 3-byte cert length + cert
    if body.len() < 6 {
        return None;
    }
    let l = ((body[3] as usize) << 16) | ((body[4] as usize) << 8) | body[5] as usize;
    body.get(6..6 + l).map(|c| c.to_vec())
}

fn direct(host: &str, stream: &mut TcpStream) -> Result<Vec<u8>, String> {
    stream
        .write_all(&client_hello(host))
        .map_err(|e| e.to_string())?;
    let mut hs: Vec<u8> = vec![]; // concatenated handshake record payloads
    for _ in 0..64 {
        let mut hdr = [0u8; 5];
        stream
            .read_exact(&mut hdr)
            .map_err(|e| format!("reading server reply: {e}"))?;
        let len = ((hdr[3] as usize) << 8) | hdr[4] as usize;
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).map_err(|e| e.to_string())?;
        match hdr[0] {
            22 => hs.extend(payload),
            21 => return Err("server sent a TLS alert (it may not offer TLS 1.2)".into()),
            _ => return Err("unexpected reply, not a TLS server".into()),
        }
        // Walk the handshake messages collected so far.
        let mut p = &hs[..];
        while p.len() >= 4 {
            let mlen = ((p[1] as usize) << 16) | ((p[2] as usize) << 8) | p[3] as usize;
            if p.len() < 4 + mlen {
                break;
            }
            if p[0] == 11 {
                return leaf_from_certificate_msg(&p[4..4 + mlen])
                    .ok_or_else(|| "empty certificate list".into());
            }
            p = &p[4 + mlen..];
        }
    }
    Err("no certificate in server reply".into())
}

fn via_openssl(host: &str, port: u16) -> Result<Vec<u8>, String> {
    let mut child = Command::new("openssl")
        .args([
            "s_client",
            "-connect",
            &format!("{host}:{port}"),
            "-servername",
            host,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "openssl is not installed".to_string())?;
    drop(child.stdin.take()); // EOF ends the session
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let pem: String = text
        .split("-----BEGIN CERTIFICATE-----")
        .nth(1)
        .and_then(|r| r.split("-----END CERTIFICATE-----").next())
        .ok_or("openssl could not fetch a certificate")?
        .to_string();
    Ok(der::base64_decode(&pem))
}

/// Connect to host:port and return the parsed leaf certificate.
pub fn fetch(host: &str, port: u16, timeout: Duration) -> Result<der::Cert, String> {
    let addr = crate::resolve_first(host, port)?;
    let mut stream =
        TcpStream::connect_timeout(&addr, timeout).map_err(|e| format!("connect: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let raw = match direct(host, &mut stream) {
        Ok(d) => d,
        Err(first) => via_openssl(host, port).map_err(|e| format!("{first}; fallback: {e}"))?,
    };
    der::parse_cert(&raw).ok_or_else(|| "could not parse the certificate".to_string())
}
