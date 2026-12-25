//! `cert` and `fw`: a native IntentShell module for the certificates on this
//! machine and the ports it offers to the network.
//!
//! `CERTFW_ETC` replaces `/etc` in tests. A server's certificate as seen from
//! outside is the `netdiag` module's job (`netdiag tls HOST`).

#[path = "../modcommon/lib.rs"]
mod common;
#[allow(dead_code)]
#[path = "../netdiag/src/der.rs"]
mod der;
mod fw;

use common::*;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: &str = "0.8.0";
const DESCRIPTION: &str = "Certificate expiry warnings, open ports and firewall rules";

const HELP: &str = "\
cert - certificate files on this machine

  cert list [PATH...] [--json]              certificates found, soonest to expire first
  cert check [PATH...] [--warn DAYS] [--json]
                                            only those expired or expiring within DAYS
                                            (30); exit 1 if there are any
  cert show FILE                            every certificate in a file
  cert match CERT KEY                       does this private key belong to this certificate?

PATH is a file or directory. Without one, the usual places are searched: Let's
Encrypt, nginx, Apache and the system's own certificate directory. Some need
root to read. For a certificate as a server presents it: netdiag tls HOST
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(match args.first().map(String::as_str) {
        Some("--ish-manifest") => {
            println!(
                "description: {DESCRIPTION}\nversion: {VERSION}\ncommand: cert\ncommand: fw\ninfo: firewall"
            );
            0
        }
        Some("--ish-info") => fw::info(),
        Some("cert") => finish("cert", dispatch(&args[1..])),
        Some("fw") => finish("fw", fw::dispatch(&args[1..])),
        _ => {
            eprintln!("ish-module-certfw: run it through IntentShell: module load certfw");
            2
        }
    });
}

fn dispatch(args: &[String]) -> Outcome {
    let sub = args.first().map(String::as_str).unwrap_or("help");
    if matches!(sub, "help" | "-h" | "--help") {
        print!("{HELP}");
        return Ok(0);
    }
    let rest = Args::new(&args[1..]);
    match sub {
        "list" | "ls" => cmd_list(rest),
        "check" => cmd_check(rest),
        "show" => cmd_show(rest),
        "match" => cmd_match(rest),
        other => Err(format!("unknown command '{other}' (try: cert help)")),
    }
}

/// The certificates of a PEM file, in order.
fn pem_certs(text: &str) -> Vec<der::Cert> {
    text.split("-----BEGIN CERTIFICATE-----")
        .skip(1)
        .filter_map(|s| s.split_once("-----END CERTIFICATE-----"))
        .filter_map(|(body, _)| der::parse_cert(&der::base64_decode(body)))
        .collect()
}

struct Found {
    path: PathBuf,
    cert: der::Cert,
    days: i64,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn days_left(c: &der::Cert) -> i64 {
    (c.not_after - now()).div_euclid(86400)
}

fn date(t: i64) -> String {
    let (y, m, d) = der::civil_from_days(t.div_euclid(86400));
    format!("{y:04}-{m:02}-{d:02}")
}

fn names(c: &der::Cert) -> String {
    if c.sans.is_empty() {
        c.subject_cn.clone()
    } else {
        c.sans.join(", ")
    }
}

fn default_places() -> Vec<PathBuf> {
    let etc = PathBuf::from(env_var("CERTFW_ETC").unwrap_or_else(|| "/etc".into()));
    let mut v: Vec<PathBuf> = [
        "letsencrypt/live",
        "nginx",
        "apache2",
        "httpd",
        "ssl",
        "pki/tls",
    ]
    .iter()
    .map(|d| etc.join(d))
    .collect();
    if env_var("CERTFW_ETC").is_none() {
        for d in [
            "/opt/homebrew/etc/nginx",
            "/opt/homebrew/etc/httpd",
            "/usr/local/etc/nginx",
            "/usr/local/etc/httpd",
        ] {
            v.push(d.into());
        }
    }
    v.retain(|p| p.is_dir());
    v
}

#[derive(Default)]
struct Scan {
    found: Vec<Found>,
    /// Real paths already read: the same file is often linked from several places.
    seen: std::collections::HashSet<PathBuf>,
    unreadable: usize,
}

impl Scan {
    /// `named` files were given by the user, so nothing about them is skipped quietly.
    fn file(&mut self, p: &Path, named: bool) -> Result<(), String> {
        let real = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        if !self.seen.insert(real) {
            return Ok(());
        }
        let text = match std::fs::read(p) {
            Ok(b) => String::from_utf8_lossy(&b).to_string(),
            Err(e) if named => return Err(format!("{}: {e}", p.display())),
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    self.unreadable += 1;
                }
                return Ok(());
            }
        };
        let certs = pem_certs(&text);
        // A long list is a set of trusted authorities, not something to renew.
        if certs.is_empty() && named {
            return Err(format!("{}: no PEM certificate in it", p.display()));
        }
        if certs.len() > 10 && !named {
            return Ok(());
        }
        // The first is the server's own; the rest are its chain, renewed with it.
        if let Some(cert) = certs.into_iter().next() {
            self.found.push(Found {
                path: p.to_path_buf(),
                days: days_left(&cert),
                cert,
            });
        }
        Ok(())
    }

    fn dir(&mut self, d: &Path, depth: usize) {
        let entries = match std::fs::read_dir(d) {
            Ok(e) => e,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    self.unreadable += 1;
                }
                return;
            }
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            let n = p.file_name().unwrap_or_default().to_string_lossy();
            if p.is_dir() {
                // /etc/ssl/certs holds the trusted authorities; links could loop.
                if depth > 0 && !p.is_symlink() && !d.join(&*n).ends_with("ssl/certs") {
                    self.dir(&p, depth - 1);
                }
            } else if [".pem", ".crt", ".cer", ".cert"]
                .iter()
                .any(|x| n.ends_with(x))
                && !n.contains("privkey")
            {
                let _ = self.file(&p, false);
            }
        }
    }
}

fn scan(paths: Vec<String>) -> Result<Scan, String> {
    let mut s = Scan::default();
    if paths.is_empty() {
        for d in default_places() {
            s.dir(&d, 4);
        }
    }
    for p in paths.iter().map(Path::new) {
        if p.is_dir() {
            s.dir(p, 8);
        } else {
            s.file(p, true)?;
        }
    }
    s.found
        .sort_by(|a, b| a.days.cmp(&b.days).then_with(|| a.path.cmp(&b.path)));
    Ok(s)
}

fn state(days: i64) -> String {
    match days {
        d if d < 0 => "expired".into(),
        0 => "expires today".into(),
        d => format!("{d} days left"),
    }
}

fn print_found(s: &Scan, found: &[&Found], json: bool) {
    let rows: Vec<Vec<String>> = found
        .iter()
        .map(|f| {
            vec![
                state(f.days),
                date(f.cert.not_after),
                names(&f.cert),
                f.cert.issuer_cn.clone(),
                f.path.display().to_string(),
            ]
        })
        .collect();
    if json {
        let v: Vec<_> = found
            .iter()
            .zip(&rows)
            .map(|(f, r)| {
                serde_json::json!({"days_left": f.days, "expires": r[1], "names": r[2],
                    "issuer": r[3], "path": r[4]})
            })
            .collect();
        print_json(&v.into());
    } else if !rows.is_empty() {
        show(
            &["state", "expires", "names", "issuer", "path"],
            &rows,
            false,
        );
    }
    if s.unreadable > 0 {
        eprintln!(
            "cert: {} files or directories could not be read (try with sudo)",
            s.unreadable
        );
    }
}

fn cmd_list(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let s = scan(a.rest()?)?;
    if s.found.is_empty() && !json {
        println!("no certificates found");
    }
    print_found(&s, &s.found.iter().collect::<Vec<_>>(), json);
    Ok(0)
}

fn cmd_check(mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let warn = a.number::<i64>(&["--warn"])?.unwrap_or(30);
    let s = scan(a.rest()?)?;
    let bad: Vec<&Found> = s.found.iter().filter(|f| f.days < warn).collect();
    if bad.is_empty() && !json {
        println!(
            "{} certificates checked, none expires within {warn} days",
            s.found.len()
        );
    }
    print_found(&s, &bad, json);
    if !bad.is_empty() {
        fire("cert:expiring", &[bad.len().to_string()]);
    }
    Ok(i32::from(!bad.is_empty()))
}

fn cmd_show(a: Args) -> Outcome {
    let p = a.at_most_one("FILE")?.ok_or("usage: cert show FILE")?;
    let text = std::fs::read(&p).map_err(|e| format!("{p}: {e}"))?;
    let certs = pem_certs(&String::from_utf8_lossy(&text));
    if certs.is_empty() {
        return Err(format!("{p}: no PEM certificate in it"));
    }
    for (i, c) in certs.iter().enumerate() {
        if i > 0 {
            println!();
        }
        println!("subject:  {}", c.subject_cn);
        println!("issuer:   {}", c.issuer_cn);
        if !c.sans.is_empty() {
            println!("names:    {}", c.sans.join(", "));
        }
        println!(
            "valid:    {} to {} ({})",
            date(c.not_before),
            date(c.not_after),
            state(days_left(c))
        );
    }
    Ok(0)
}

fn cmd_match(a: Args) -> Outcome {
    let v = a.rest()?;
    let [cert_file, key_file] = &v[..] else {
        return Err("usage: cert match CERT KEY".into());
    };
    if !have("openssl") {
        return Err("this needs openssl".into());
    }
    // An encrypted key would make openssl ask for its passphrase, and wait.
    let of_key = capture(&[
        "openssl", "pkey", "-in", key_file, "-pubout", "-passin", "pass:",
    ])
    .map_err(|_| format!("{key_file}: cannot read it as an unencrypted private key"))?;
    let of_cert = capture(&["openssl", "x509", "-in", cert_file, "-noout", "-pubkey"])
        .map_err(|_| format!("{cert_file}: cannot read it as a certificate"))?;
    if of_key.trim() == of_cert.trim() {
        println!("yes, {key_file} belongs to {cert_file}");
        Ok(0)
    } else {
        println!("no, {key_file} belongs to another certificate");
        Ok(1)
    }
}
