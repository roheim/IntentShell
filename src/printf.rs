//! The `printf` builtin: `%s %b %c %d %i %u %o %x %X %e %E %f %F %g %G %q
//! %(FORMAT)T %%` with the usual flags, width and precision.

/// The formatted text and the first problem found, if any. As in `sh`, the
/// format is used again until every argument has been printed.
pub fn format(
    fmt: &str,
    args: &[String],
    unescape: fn(&str) -> String,
) -> (String, Option<String>) {
    let fmt: Vec<char> = unescape(fmt).chars().collect();
    let mut out = String::new();
    let mut problem = None;
    let mut used = 0;
    loop {
        let before = used;
        let mut i = 0;
        while i < fmt.len() {
            if fmt[i] != '%' {
                out.push(fmt[i]);
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            let mut next = || {
                let a = args.get(used).cloned();
                used += 1;
                a
            };
            let mut spec = Spec::default();
            while let Some(c) = fmt.get(i).filter(|c| "-0+ #".contains(**c)) {
                match c {
                    '-' => spec.left = true,
                    '0' => spec.zero = true,
                    '+' => spec.sign = "+",
                    ' ' if spec.sign.is_empty() => spec.sign = " ",
                    '#' => spec.alternate = true,
                    _ => {}
                }
                i += 1;
            }
            let mut count = |i: &mut usize| -> Option<i64> {
                if fmt.get(*i) == Some(&'*') {
                    *i += 1;
                    return Some(next().and_then(|a| a.parse().ok()).unwrap_or(0));
                }
                let digits: String = fmt[*i..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                *i += digits.len();
                digits.parse().ok()
            };
            if let Some(w) = count(&mut i) {
                spec.left |= w < 0;
                spec.width = w.unsigned_abs().min(1 << 20) as usize;
            }
            if fmt.get(i) == Some(&'.') {
                i += 1;
                spec.precision = Some(count(&mut i).unwrap_or(0).clamp(0, 1 << 20) as usize);
            }
            let Some(&conv) = fmt.get(i) else {
                out.extend(&fmt[start..]);
                break;
            };
            i += 1;
            if conv == '(' {
                let rest = &fmt[i..];
                let close = rest.windows(2).position(|w| w == [')', 'T']);
                if let Some(close) = close {
                    let form: String = rest[..close].iter().collect();
                    i += close + 2;
                    let arg = next();
                    let seconds = match arg.as_deref().map(str::trim) {
                        // -1 is now, and so is nothing at all.
                        None | Some("" | "-1") => crate::history::now_unix() as i64,
                        Some("-2") => started() as i64,
                        Some(s) => integer(s).unwrap_or_else(|| {
                            problem.get_or_insert_with(|| format!("'{s}' is not a number"));
                            0
                        }),
                    };
                    let form = if form.is_empty() { "%X" } else { &form };
                    let text = crate::sys::format_time(form, seconds);
                    spec.zero = false;
                    spec.pad(&mut out, "", &cut(&text, spec.precision));
                    continue;
                }
            }
            if conv == '%' {
                out.push('%');
                continue;
            }
            if !"sbcdiuoxXeEfFgGq".contains(conv) {
                problem.get_or_insert_with(|| {
                    format!(
                        "unsupported conversion '{}'",
                        String::from_iter(&fmt[start..i])
                    )
                });
                out.extend(&fmt[start..i]);
                continue;
            }
            let arg = next();
            let text = arg.clone().unwrap_or_default();
            let mut bad = || {
                problem.get_or_insert_with(|| format!("'{text}' is not a number"));
            };
            let (prefix, body) = match conv {
                's' => (String::new(), cut(&text, spec.precision)),
                'b' => (String::new(), cut(&unescape(&text), spec.precision)),
                'q' => (String::new(), cut(&quote(&text), spec.precision)),
                'c' => (String::new(), text.chars().take(1).collect()),
                'e' | 'E' | 'f' | 'F' | 'g' | 'G' => {
                    let v: f64 = match arg.as_deref().map(str::trim) {
                        None | Some("") => 0.0,
                        Some(s) => s.parse().unwrap_or_else(|_| {
                            bad();
                            0.0
                        }),
                    };
                    let p = spec.precision.unwrap_or(6);
                    let digits = match conv {
                        'f' | 'F' => format!("{:.p$}", v.abs()),
                        'g' | 'G' => general(v.abs(), p, conv == 'G', spec.alternate),
                        _ => exponent(v.abs(), p, conv == 'E'),
                    };
                    let sign = if v.is_sign_negative() { "-" } else { spec.sign };
                    (sign.to_string(), digits)
                }
                _ => {
                    let v = match arg.as_deref().map(str::trim) {
                        None | Some("") => 0,
                        Some(s) => integer(s).unwrap_or_else(|| {
                            bad();
                            0
                        }),
                    };
                    let signed = matches!(conv, 'd' | 'i');
                    let mut digits = match conv {
                        'o' => format!("{:o}", v as u64),
                        'x' => format!("{:x}", v as u64),
                        'X' => format!("{:X}", v as u64),
                        'u' => (v as u64).to_string(),
                        _ => v.unsigned_abs().to_string(),
                    };
                    if let Some(p) = spec.precision {
                        digits = "0".repeat(p.saturating_sub(digits.len())) + &digits;
                        spec.zero = false;
                    }
                    let prefix = match conv {
                        _ if signed && v < 0 => "-",
                        _ if signed => spec.sign,
                        'x' if spec.alternate && v != 0 => "0x",
                        'X' if spec.alternate && v != 0 => "0X",
                        'o' if spec.alternate && !digits.starts_with('0') => "0",
                        _ => "",
                    };
                    (prefix.to_string(), digits)
                }
            };
            spec.zero &= !matches!(conv, 's' | 'b' | 'c' | 'q');
            spec.pad(&mut out, &prefix, &body);
        }
        if used >= args.len() || used == before {
            break;
        }
    }
    (out, problem)
}

#[derive(Default)]
struct Spec {
    left: bool,
    zero: bool,
    alternate: bool,
    sign: &'static str,
    width: usize,
    precision: Option<usize>,
}

impl Spec {
    fn pad(&self, out: &mut String, prefix: &str, body: &str) {
        let len = prefix.chars().count() + body.chars().count();
        let fill = self.width.saturating_sub(len);
        if self.left {
            out.push_str(prefix);
            out.push_str(body);
            out.extend(std::iter::repeat(' ').take(fill));
        } else if self.zero {
            out.push_str(prefix);
            out.extend(std::iter::repeat('0').take(fill));
            out.push_str(body);
        } else {
            out.extend(std::iter::repeat(' ').take(fill));
            out.push_str(prefix);
            out.push_str(body);
        }
    }
}

fn cut(s: &str, precision: Option<usize>) -> String {
    match precision {
        Some(p) => s.chars().take(p).collect(),
        None => s.to_string(),
    }
}

/// `%d` takes decimal, `0x` hex, leading-zero octal and `'c` (a character).
fn integer(s: &str) -> Option<i64> {
    if let Some(c) = s.strip_prefix(['\'', '"']) {
        return c.chars().next().map(|c| c as i64);
    }
    let (negative, digits) = match s.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let v = if let Some(hex) = digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).ok()?
    } else if digits.len() > 1 && digits.starts_with('0') {
        i64::from_str_radix(&digits[1..], 8).ok()?
    } else if negative {
        return s.parse().ok();
    } else {
        digits.parse().ok()?
    };
    Some(if negative { v.wrapping_neg() } else { v })
}

/// C's `%e`: at least two digits of exponent, with its sign.
fn exponent(v: f64, precision: usize, upper: bool) -> String {
    let s = format!("{v:.precision$e}");
    let Some((mantissa, exp)) = s.split_once('e') else {
        return s;
    };
    let exp: i32 = exp.parse().unwrap_or(0);
    let sign = if exp < 0 { '-' } else { '+' };
    let e = if upper { 'E' } else { 'e' };
    format!("{mantissa}{e}{sign}{:02}", exp.abs())
}

/// C's `%g`: whichever of `%e` and `%f` is shorter, without zeros at the end.
fn general(v: f64, precision: usize, upper: bool, zeros: bool) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    let digits = precision.max(1);
    let written = exponent(v, digits - 1, upper);
    let power: i32 = written
        .rsplit(['e', 'E'])
        .next()
        .and_then(|e| e.parse().ok())
        .unwrap_or(0);
    let trim = |s: &str| match s.contains('.') && !zeros {
        true => s.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => s.to_string(),
    };
    if power < -4 || power >= digits as i32 {
        let at = written.find(['e', 'E']).unwrap_or(written.len());
        return trim(&written[..at]) + &written[at..];
    }
    let decimals = (digits as i32 - 1 - power).max(0) as usize;
    trim(&format!("{v:.decimals$}"))
}

/// When the shell started, for `%(...)T` with -2.
pub fn started() -> u64 {
    static STARTED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *STARTED.get_or_init(crate::history::now_unix)
}

/// `text` so that the shell reads it back as one word.
pub fn quote(text: &str) -> String {
    if text.is_empty() {
        return "''".to_string();
    }
    if text.chars().any(char::is_control) {
        let mut out = "$'".to_string();
        for c in text.chars() {
            match c {
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                '\r' => out.push_str("\\r"),
                '\x1b' => out.push_str("\\E"),
                '\\' | '\'' => out.extend(['\\', c]),
                c if c.is_control() => out.push_str(&format!("\\{:03o}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('\'');
        return out;
    }
    let plain = |c: char| c.is_alphanumeric() || "%+-./:=@_".contains(c);
    if cfg!(windows) && !text.chars().all(plain) {
        // The backslash is for paths there.
        return format!("'{}'", text.replace('\'', "'\\''"));
    }
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        let special = match c {
            '~' | '#' => i == 0,
            _ => " !\"$&'()*,;<>?[\\]^`{|}".contains(c),
        };
        if special {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
