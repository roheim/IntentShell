//! The `printf` builtin: `%s %b %c %d %i %u %o %x %X %e %E %f %F %%` with
//! the usual flags, width and precision.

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
            if conv == '%' {
                out.push('%');
                continue;
            }
            if !"sbcdiuoxXeEfF".contains(conv) {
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
                'c' => (String::new(), text.chars().take(1).collect()),
                'e' | 'E' | 'f' | 'F' => {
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
            spec.zero &= !matches!(conv, 's' | 'b' | 'c');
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
