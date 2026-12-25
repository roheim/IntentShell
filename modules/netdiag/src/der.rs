//! Minimal DER / X.509 reader: just enough to get validity, names and SANs.

pub struct Tlv<'a> {
    pub tag: u8,
    pub body: &'a [u8],
}

/// Read one TLV from the front of `d`; returns it and the rest.
pub fn read(d: &[u8]) -> Option<(Tlv<'_>, &[u8])> {
    let tag = *d.first()?;
    let l0 = *d.get(1)? as usize;
    let (len, hdr) = if l0 < 0x80 {
        (l0, 2)
    } else {
        let n = l0 & 0x7f;
        if n == 0 || n > 4 || d.len() < 2 + n {
            return None;
        }
        let mut v = 0usize;
        for b in &d[2..2 + n] {
            v = (v << 8) | *b as usize;
        }
        (v, 2 + n)
    };
    let end = hdr.checked_add(len)?;
    if d.len() < end {
        return None;
    }
    Some((
        Tlv {
            tag,
            body: &d[hdr..end],
        },
        &d[end..],
    ))
}

fn children(d: &[u8]) -> Vec<Tlv<'_>> {
    let mut out = vec![];
    let mut rest = d;
    while !rest.is_empty() {
        match read(rest) {
            Some((t, r)) => {
                out.push(t);
                rest = r;
            }
            None => break,
        }
    }
    out
}

#[derive(Debug, Default, PartialEq)]
pub struct Cert {
    pub subject_cn: String,
    pub issuer_cn: String,
    pub not_before: i64,
    pub not_after: i64,
    pub sans: Vec<String>,
}

/// Days from civil date to 1970-01-01 (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// UTCTime (YYMMDDHHMMSSZ) or GeneralizedTime (YYYYMMDDHHMMSSZ) to unix seconds.
pub fn parse_time(t: &Tlv) -> Option<i64> {
    let s = std::str::from_utf8(t.body).ok()?;
    let (year, rest) = match t.tag {
        0x17 if s.len() >= 12 => {
            let yy: i64 = s.get(0..2)?.parse().ok()?;
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, s.get(2..)?)
        }
        0x18 if s.len() >= 14 => (s.get(0..4)?.parse().ok()?, s.get(4..)?),
        _ => return None,
    };
    let n = |a: usize| -> Option<i64> { rest.get(a..a + 2)?.parse().ok() };
    let (mo, d, h, mi, se) = (n(0)?, n(2)?, n(4)?, n(6)?, n(8)?);
    Some(days_from_civil(year, mo, d) * 86400 + h * 3600 + mi * 60 + se)
}

fn common_name(name: &[u8]) -> String {
    // Name = SEQ OF RDN(SET OF SEQ{ oid, value })
    for rdn in children(name) {
        for atv in children(rdn.body) {
            let kids = children(atv.body);
            if kids.len() == 2 && kids[0].body == [0x55, 0x04, 0x03] {
                return String::from_utf8_lossy(kids[1].body).into_owned();
            }
        }
    }
    String::new()
}

pub fn parse_cert(der: &[u8]) -> Option<Cert> {
    let (cert, _) = read(der)?;
    let (tbs, _) = read(cert.body)?;
    let mut items = children(tbs.body);
    if items.first().map(|t| t.tag) == Some(0xa0) {
        items.remove(0); // version
    }
    // serial, signature alg, issuer, validity, subject, spki, [extensions...]
    if items.len() < 6 {
        return None;
    }
    let issuer = common_name(items[2].body);
    let validity = children(items[3].body);
    if validity.len() != 2 {
        return None;
    }
    let mut c = Cert {
        issuer_cn: issuer,
        subject_cn: common_name(items[4].body),
        not_before: parse_time(&validity[0])?,
        not_after: parse_time(&validity[1])?,
        sans: vec![],
    };
    for ext in items.iter().skip(6).filter(|t| t.tag == 0xa3) {
        let Some((seq, _)) = read(ext.body) else {
            continue;
        };
        for e in children(seq.body) {
            let k = children(e.body);
            // SEQ { oid, [critical], OCTET STRING }
            if k.len() >= 2 && k[0].body == [0x55, 0x1d, 0x11] {
                if let Some((names, _)) = read(k[k.len() - 1].body) {
                    for n in children(names.body) {
                        if n.tag == 0x82 {
                            c.sans.push(String::from_utf8_lossy(n.body).into_owned());
                        }
                    }
                }
            }
        }
    }
    Some(c)
}

/// Does certificate name `pat` (may start with `*.`) cover `host`?
pub fn name_matches(pat: &str, host: &str) -> bool {
    let (pat, host) = (pat.to_ascii_lowercase(), host.to_ascii_lowercase());
    match pat.strip_prefix("*.") {
        Some(suffix) => match host.split_once('.') {
            Some((label, rest)) => !label.is_empty() && rest == suffix,
            None => false,
        },
        None => pat == host,
    }
}

pub fn host_covered(c: &Cert, host: &str) -> bool {
    if c.sans.is_empty() {
        name_matches(&c.subject_cn, host)
    } else {
        c.sans.iter().any(|s| name_matches(s, host))
    }
}

pub fn base64_decode(s: &str) -> Vec<u8> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
        for z in [-1000, 0, 11017, 20000, 25000] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
    }

    #[test]
    fn times() {
        let t = Tlv {
            tag: 0x17,
            body: b"270102124300Z",
        };
        assert_eq!(
            parse_time(&t),
            Some(days_from_civil(2027, 1, 2) * 86400 + 12 * 3600 + 43 * 60)
        );
        let g = Tlv {
            tag: 0x18,
            body: b"20500101000000Z",
        };
        assert_eq!(parse_time(&g), Some(days_from_civil(2050, 1, 1) * 86400));
        let old = Tlv {
            tag: 0x17,
            body: b"990101000000Z",
        };
        assert_eq!(parse_time(&old), Some(days_from_civil(1999, 1, 1) * 86400));
    }

    #[test]
    fn wildcard_names() {
        assert!(name_matches("*.example.com", "www.example.com"));
        assert!(!name_matches("*.example.com", "example.com"));
        assert!(!name_matches("*.example.com", "a.b.example.com"));
        assert!(name_matches("Example.COM", "example.com"));
    }

    #[test]
    fn base64() {
        assert_eq!(base64_decode("aGVsbG8="), b"hello");
        assert_eq!(base64_decode("aGVs\nbG8h"), b"hello!");
    }

    #[test]
    fn tlv_lengths() {
        let (t, rest) = read(&[0x30, 0x81, 0x02, 1, 2, 9]).unwrap();
        assert_eq!((t.tag, t.body, rest), (0x30, &[1u8, 2][..], &[9u8][..]));
        assert!(read(&[0x30, 0x05, 1]).is_none());
    }
}
