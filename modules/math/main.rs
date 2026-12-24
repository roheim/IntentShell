//! `ish-module-math`: the native `math` module for IntentShell.
//!
//! A calculator and maths toolbox (expressions, statistics, unit/base/time
//! conversion, loans, primes, big numbers, matrices, equations, plots). It is
//! a native module: `ish` runs `BIN --ish-manifest` once when the module is
//! loaded and then `BIN math ARGS` / `BIN calc ARGS` for each command.
//!
//! Settings (environment): `MATH_PREC` significant digits shown (default 12),
//! `MATH_ANGLE` rad (default) or deg, `MATH_VARS` file where variables are kept
//! (default `$INTENTSHELL_HOME/math.vars`).
//!
//! Standard library only, so it builds with the rest of the crate.
// The big-number loops index two arrays with one counter; iterators read worse here.
#![allow(clippy::needless_range_loop)]

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Write;
use std::path::PathBuf;

const PI: f64 = std::f64::consts::PI;
const E: f64 = std::f64::consts::E;
const DIG: &str = "0123456789abcdefghijklmnopqrstuvwxyz";
const MAX_SAFE: f64 = 9007199254740992.0;

type R<T> = Result<T, String>;

macro_rules! pr {
    ($($a:tt)*) => {{
        let _ = writeln!(std::io::stdout(), $($a)*);
    }};
}

// ------------------------------------------------------------ number helpers --

/// C-style `%.{p}g`.
fn format_g(x: f64, p: usize) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let p = p.max(1);
    if x == 0.0 {
        return if x.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let es = format!("{:.*e}", p - 1, x);
    let (mant, exp) = es.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    if exp < -4 || exp >= p as i32 {
        let m = strip_zeros(mant);
        format!("{}e{}{:02}", m, if exp < 0 { '-' } else { '+' }, exp.abs())
    } else {
        let dec = (p as i32 - 1 - exp).max(0) as usize;
        strip_zeros(&format!("{:.*}", dec, x))
    }
}

fn strip_zeros(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

/// Length of the number at the start of `c` (`12`, `1.5`, `.5`, `1e-3`), or 0.
fn scan_number(c: &[char]) -> usize {
    let n = c.len();
    let mut i;
    let digits = |from: usize| c[from..].iter().take_while(|d| d.is_ascii_digit()).count();
    let k = digits(0);
    if k > 0 {
        i = k;
        if i < n && c[i] == '.' {
            i += 1;
            i += digits(i);
        }
    } else if n > 1 && c[0] == '.' && c[1].is_ascii_digit() {
        i = 1 + digits(1);
    } else {
        return 0;
    }
    if i < n && (c[i] == 'e' || c[i] == 'E') {
        let mut j = i + 1;
        if j < n && (c[j] == '+' || c[j] == '-') {
            j += 1;
        }
        let k = digits(j);
        if k > 0 {
            i = j + k;
        }
    }
    i
}

fn isnum(s: &str) -> bool {
    let c: Vec<char> = s.chars().collect();
    let sign = usize::from(!c.is_empty() && (c[0] == '+' || c[0] == '-'));
    let n = scan_number(&c[sign..]);
    n > 0 && sign + n == c.len()
}

/// awk's `s + 0`: the leading number of `s`, else 0.
fn atof(s: &str) -> f64 {
    let t = s.trim_start();
    let c: Vec<char> = t.chars().collect();
    let sign = usize::from(!c.is_empty() && (c[0] == '+' || c[0] == '-'));
    let n = scan_number(&c[sign..]);
    if n == 0 {
        return 0.0;
    }
    c[..sign + n]
        .iter()
        .collect::<String>()
        .parse()
        .unwrap_or(0.0)
}

fn fixed(x: f64, d: usize) -> String {
    format!("{:.*}", d, x)
}

fn money(x: f64) -> String {
    let neg = x < 0.0;
    let x = if neg { -x } else { x };
    let s = format!("{:.2}", x);
    let (ip, fp) = s.split_at(s.len() - 3);
    let mut r = String::new();
    let b = ip.as_bytes();
    for (i, ch) in b.iter().enumerate() {
        if i > 0 && (b.len() - i) % 3 == 0 {
            r.push(',');
        }
        r.push(*ch as char);
    }
    format!("{}{}{}", if neg { "-" } else { "" }, r, fp)
}

fn pad(s: &str, w: usize) -> String {
    let n = s.chars().count();
    format!("{}{}", " ".repeat(w.saturating_sub(n)), s)
}
fn padr(s: &str, w: usize) -> String {
    let n = s.chars().count();
    format!("{}{}", s, " ".repeat(w.saturating_sub(n)))
}

fn gcd2(a: f64, b: f64) -> f64 {
    let (mut a, mut b) = (a.abs(), b.abs());
    while b != 0.0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

fn gcd_u(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

fn clean(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        0.0
    } else {
        x
    }
}
fn clean2(x: f64) -> f64 {
    if x.abs() < 1e-11 {
        0.0
    } else {
        x
    }
}

fn split_runs(s: &str, seps: &[char]) -> Vec<String> {
    // awk split(s, a, /[seps]+/): runs collapse, leading/trailing separators leave empty fields.
    let mut out = vec![String::new()];
    let mut in_sep = false;
    for ch in s.chars() {
        if seps.contains(&ch) {
            if !in_sep {
                out.push(String::new());
                in_sep = true;
            }
        } else {
            in_sep = false;
            out.last_mut().unwrap().push(ch);
        }
    }
    out
}

fn sort_f(v: &mut [f64]) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
}

// ------------------------------------------------------------------- units --

struct Units {
    uf: HashMap<String, f64>,
    uc: HashMap<String, String>,
    lc: HashMap<String, String>,
    cats: Vec<(String, String)>,
}

impl Units {
    fn new() -> Units {
        let mut u = Units {
            uf: HashMap::new(),
            uc: HashMap::new(),
            lc: HashMap::new(),
            cats: vec![],
        };
        let t: Vec<(&str, f64, &str)> = vec![
            ("length", 1.0, "m|meter|meters|metre|metres"),
            ("length", 1000.0, "km|kilometer|kilometers"),
            ("length", 0.01, "cm|centimeter|centimeters"),
            ("length", 0.001, "mm|millimeter|millimeters"),
            ("length", 1e-6, "um|micron|microns"),
            ("length", 1e-9, "nm"),
            ("length", 0.0254, "in|inch|inches"),
            ("length", 0.3048, "ft|foot|feet"),
            ("length", 0.9144, "yd|yard|yards"),
            ("length", 1609.344, "mi|mile|miles"),
            ("length", 1852.0, "nmi"),
            ("length", 9460730472580800.0, "ly"),
            ("length", 149597870700.0, "au"),
            ("mass", 1.0, "kg|kilogram|kilograms"),
            ("mass", 0.001, "g|gram|grams"),
            ("mass", 1e-6, "mg|milligram|milligrams"),
            ("mass", 1e-9, "ug"),
            ("mass", 1000.0, "t|tonne|tonnes"),
            ("mass", 0.45359237, "lb|lbs|pound|pounds"),
            ("mass", 0.028349523125, "oz|ounce|ounces"),
            ("mass", 6.35029318, "st|stone"),
            ("mass", 907.18474, "ton|tons"),
            ("volume", 1.0, "l|liter|liters|litre|litres"),
            ("volume", 0.001, "ml|milliliter|milliliters"),
            ("volume", 0.01, "cl"),
            ("volume", 0.1, "dl"),
            ("volume", 1000.0, "m3"),
            ("volume", 0.001, "cm3|cc"),
            ("volume", 3.785411784, "gal|gallon|gallons"),
            ("volume", 4.54609, "galuk"),
            ("volume", 0.946352946, "qt|quart|quarts"),
            ("volume", 0.473176473, "pt|pint|pints"),
            ("volume", 0.2365882365, "cup|cups"),
            ("volume", 0.0295735295625, "floz"),
            ("volume", 0.01478676478125, "tbsp"),
            ("volume", 0.00492892159375, "tsp"),
            ("area", 1.0, "m2"),
            ("area", 1e6, "km2"),
            ("area", 1e-4, "cm2"),
            ("area", 1e-6, "mm2"),
            ("area", 1e4, "ha|hectare|hectares"),
            ("area", 4046.8564224, "acre|acres"),
            ("area", 0.09290304, "ft2|sqft"),
            ("area", 0.00064516, "in2|sqin"),
            ("area", 0.83612736, "yd2"),
            ("area", 2589988.110336, "mi2|sqmi"),
            ("speed", 1.0, "m/s|mps"),
            ("speed", 1.0 / 3.6, "km/h|kph|kmh"),
            ("speed", 0.44704, "mph"),
            ("speed", 1852.0 / 3600.0, "kn|kt|knot|knots"),
            ("speed", 0.3048, "ft/s|fps"),
            ("speed", 340.29, "mach"),
            ("time", 1.0, "s|sec|secs|second|seconds"),
            ("time", 0.001, "ms"),
            ("time", 1e-6, "us"),
            ("time", 1e-9, "ns"),
            ("time", 60.0, "min|mins|minute|minutes"),
            ("time", 3600.0, "h|hr|hrs|hour|hours"),
            ("time", 86400.0, "d|day|days"),
            ("time", 604800.0, "wk|week|weeks"),
            ("time", 2629746.0, "mo|month|months"),
            ("time", 31556952.0, "y|yr|year|years"),
            ("data", 1.0, "B|byte|bytes"),
            ("data", 0.125, "b|bit|bits"),
            ("data", 1e3, "kB|KB"),
            ("data", 1e6, "MB"),
            ("data", 1e9, "GB"),
            ("data", 1e12, "TB"),
            ("data", 1e15, "PB"),
            ("data", 1024.0, "KiB"),
            ("data", 1048576.0, "MiB"),
            ("data", 1073741824.0, "GiB"),
            ("data", 1099511627776.0, "TiB"),
            ("data", 1125899906842624.0, "PiB"),
            ("data", 125.0, "Kb|kbit"),
            ("data", 125000.0, "Mb|mbit"),
            ("data", 125000000.0, "Gb|gbit"),
            ("data", 125000000000.0, "Tb|tbit"),
            ("pressure", 1.0, "pa"),
            ("pressure", 1000.0, "kpa"),
            ("pressure", 1e6, "mpa"),
            ("pressure", 1e5, "bar"),
            ("pressure", 100.0, "mbar|hpa"),
            ("pressure", 6894.757293168, "psi"),
            ("pressure", 101325.0, "atm"),
            ("pressure", 133.322387415, "mmhg|torr"),
            ("pressure", 3386.389, "inhg"),
            ("energy", 1.0, "j|joule|joules"),
            ("energy", 1000.0, "kj"),
            ("energy", 4.184, "cal"),
            ("energy", 4184.0, "kcal"),
            ("energy", 3600.0, "wh"),
            ("energy", 3.6e6, "kwh"),
            ("energy", 1055.05585262, "btu"),
            ("energy", 1.602176634e-19, "ev"),
            ("power", 1.0, "w|watt|watts"),
            ("power", 1000.0, "kw"),
            ("power", 745.699872, "hp"),
            ("angle", 1.0, "rad|radian|radians"),
            ("angle", PI / 180.0, "deg|degree|degrees"),
            ("angle", PI / 200.0, "grad|gon"),
            ("angle", 2.0 * PI, "turn|rev"),
            ("angle", PI / 10800.0, "arcmin"),
            ("angle", PI / 648000.0, "arcsec"),
        ];
        for (cat, factor, names) in t {
            let parts: Vec<&str> = names.split('|').collect();
            for p in &parts {
                u.uf.insert(p.to_string(), factor);
                u.uc.insert(p.to_string(), cat.to_string());
            }
            match u.cats.iter_mut().find(|(c, _)| c == cat) {
                Some((_, list)) => {
                    list.push(' ');
                    list.push_str(parts[0]);
                }
                None => u.cats.push((cat.to_string(), parts[0].to_string())),
            }
        }
        for n in ["c", "celsius", "f", "fahrenheit", "k", "kelvin"] {
            u.uc.insert(n.to_string(), "temperature".to_string());
        }
        u.cats
            .push(("temperature".to_string(), "c f k".to_string()));
        for (k, v) in [
            ("kb", "kB"),
            ("mb", "MB"),
            ("gb", "GB"),
            ("tb", "TB"),
            ("pb", "PB"),
            ("kib", "KiB"),
            ("mib", "MiB"),
            ("gib", "GiB"),
            ("tib", "TiB"),
            ("pib", "PiB"),
        ] {
            u.lc.insert(k.to_string(), v.to_string());
        }
        u
    }

    fn lookup(&self, u: &str) -> Option<String> {
        if self.uc.contains_key(u) {
            return Some(u.to_string());
        }
        let l = u.to_lowercase();
        if let Some(v) = self.lc.get(&l) {
            return Some(v.clone());
        }
        self.uc.contains_key(&l).then_some(l)
    }
}

fn to_kelvin(x: f64, u: &str) -> f64 {
    match u {
        "c" | "celsius" => x + 273.15,
        "f" | "fahrenheit" => (x - 32.0) * 5.0 / 9.0 + 273.15,
        _ => x,
    }
}
fn from_kelvin(x: f64, u: &str) -> f64 {
    match u {
        "c" | "celsius" => x - 273.15,
        "f" | "fahrenheit" => (x - 273.15) * 9.0 / 5.0 + 32.0,
        _ => x,
    }
}

// ------------------------------------------------------------- big numbers --

fn bnorm(s: &str) -> String {
    let t = s.trim_start_matches('0');
    if t.is_empty() {
        "0".into()
    } else {
        t.into()
    }
}

fn bcmp(a: &str, b: &str) -> i32 {
    if a.len() != b.len() {
        return if a.len() < b.len() { -1 } else { 1 };
    }
    match a.cmp(b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

fn badd(a: &str, b: &str) -> String {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j, mut c) = (a.len(), b.len(), 0u8);
    let mut r: Vec<u8> = vec![];
    while i > 0 || j > 0 || c > 0 {
        let mut d = c;
        if i > 0 {
            i -= 1;
            d += a[i] - b'0';
        }
        if j > 0 {
            j -= 1;
            d += b[j] - b'0';
        }
        r.push(b'0' + d % 10);
        c = d / 10;
    }
    r.reverse();
    bnorm(&String::from_utf8(r).unwrap())
}

/// a >= b
fn bsub(a: &str, b: &str) -> String {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j, mut c) = (a.len(), b.len(), 0i32);
    let mut r: Vec<u8> = vec![];
    while i > 0 {
        i -= 1;
        let mut d = (a[i] - b'0') as i32 - c;
        if j > 0 {
            j -= 1;
            d -= (b[j] - b'0') as i32;
        }
        if d < 0 {
            d += 10;
            c = 1;
        } else {
            c = 0;
        }
        r.push(b'0' + d as u8);
    }
    r.reverse();
    bnorm(&String::from_utf8(r).unwrap())
}

fn bmul(a: &str, b: &str) -> String {
    if a == "0" || b == "0" {
        return "0".into();
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut res = vec![0u64; a.len() + b.len()];
    for (i, x) in a.iter().rev().enumerate() {
        for (j, y) in b.iter().rev().enumerate() {
            res[i + j] += (x - b'0') as u64 * (y - b'0') as u64;
        }
    }
    let mut carry = 0u64;
    let mut out: Vec<u8> = vec![];
    for v in res {
        let t = v + carry;
        out.push(b'0' + (t % 10) as u8);
        carry = t / 10;
    }
    out.reverse();
    bnorm(&String::from_utf8(out).unwrap())
}

fn bdivmod(a: &str, b: &str) -> R<(String, String)> {
    if b == "0" {
        return Err("division by zero".into());
    }
    let mut rem = "0".to_string();
    let mut q = String::new();
    for ch in a.chars() {
        rem = bnorm(&format!("{rem}{ch}"));
        let mut cnt = 0;
        while bcmp(&rem, b) >= 0 {
            rem = bsub(&rem, b);
            cnt += 1;
        }
        q.push_str(&cnt.to_string());
    }
    Ok((bnorm(&q), rem))
}

fn bpow(a: &str, mut e: u64) -> R<String> {
    let mut r = "1".to_string();
    let mut base = a.to_string();
    while e > 0 {
        if e % 2 == 1 {
            r = bmul(&r, &base);
        }
        e /= 2;
        if e > 0 {
            base = bmul(&base, &base);
        }
        if r.len() > 100000 || base.len() > 100000 {
            return Err("result too large".into());
        }
    }
    Ok(r)
}

fn bsplit(s: &str) -> R<(i32, String)> {
    let (sign, rest) = if let Some(r) = s.strip_prefix('-') {
        (-1, r)
    } else if let Some(r) = s.strip_prefix('+') {
        (1, r)
    } else {
        (1, s)
    };
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("not a whole number: {s}"));
    }
    Ok((sign, bnorm(rest)))
}

fn bsigned(sign: i32, mag: String) -> String {
    if sign < 0 && mag != "0" {
        format!("-{mag}")
    } else {
        mag
    }
}

// ---------------------------------------------------------------- matrices --

#[derive(Clone, Default)]
struct Mat {
    r: usize,
    c: usize,
    d: Vec<Vec<f64>>,
}

impl Mat {
    fn new(r: usize, c: usize) -> Mat {
        Mat {
            r,
            c,
            d: vec![vec![0.0; c]; r],
        }
    }
}

// ------------------------------------------------------------- the engine --

struct Ctx {
    prec: usize,
    deg: bool,
    vars: HashMap<String, f64>,
    vars_path: Option<PathBuf>,
    rng: u64,
    s: Vec<char>,
    p: usize,
    var: String,
    fexpr: String,
    exit_code: i32,
}

fn fmt_with(x: f64, prec: usize) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x > 1.7e308 {
        return "inf".into();
    }
    if x < -1.7e308 {
        return "-inf".into();
    }
    if x == x.trunc() && x < MAX_SAFE && x > -MAX_SAFE {
        return format!("{}", x as i64);
    }
    format_g(x, prec)
}

fn valid_ident(s: &str) -> bool {
    let mut it = s.chars();
    matches!(it.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && it.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Ctx {
    fn new() -> Ctx {
        let prec = std::env::var("MATH_PREC")
            .ok()
            .map(|v| atof(&v))
            .unwrap_or(12.0);
        let prec = if !(1.0..=17.0).contains(&prec) {
            12
        } else {
            prec as usize
        };
        let deg = std::env::var("MATH_ANGLE")
            .map(|v| v == "deg")
            .unwrap_or(false);
        let vars_path = match std::env::var("MATH_VARS") {
            Ok(v) if !v.is_empty() => Some(PathBuf::from(v)),
            _ => match std::env::var("INTENTSHELL_HOME") {
                Ok(h) if !h.is_empty() => Some(PathBuf::from(h).join("math.vars")),
                _ => std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".intentshell").join("math.vars")),
            },
        };
        let mut c = Ctx {
            prec,
            deg,
            vars: HashMap::new(),
            vars_path,
            rng: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(88172645463325252)
                | 1,
            s: vec![],
            p: 0,
            var: "x".into(),
            fexpr: String::new(),
            exit_code: 0,
        };
        c.load_vars();
        c
    }

    fn fmt(&self, x: f64) -> String {
        fmt_with(x, self.prec)
    }

    fn rand(&mut self) -> f64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    // ----- variables
    fn load_vars(&mut self) {
        let Some(p) = &self.vars_path else { return };
        let Ok(text) = fs::read_to_string(p) else {
            return;
        };
        for line in text.lines() {
            let mut f = line.split_whitespace();
            if let (Some(k), Some(v)) = (f.next(), f.next()) {
                if isnum(v) {
                    self.vars.insert(k.to_string(), atof(v));
                }
            }
        }
    }

    fn save_vars(&self) {
        let Some(p) = &self.vars_path else { return };
        if let Some(dir) = p.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let sorted: BTreeMap<&String, &f64> = self.vars.iter().collect();
        let mut out = String::new();
        for (k, v) in sorted {
            out.push_str(&format!("{} {}\n", k, format_g(*v, 17)));
        }
        let _ = fs::write(p, out);
    }

    fn set_var(&mut self, name: &str, val: f64) -> R<()> {
        if !valid_ident(name) {
            return Err(format!("bad variable name '{name}'"));
        }
        self.vars.insert(name.to_string(), val);
        Ok(())
    }

    fn get_var(&mut self, name: &str) -> R<f64> {
        if let Some(v) = self.vars.get(name) {
            return Ok(*v);
        }
        let l = name.to_lowercase();
        if let Some(v) = self.vars.get(&l) {
            return Ok(*v);
        }
        match l.as_str() {
            "pi" => Ok(PI),
            "e" => Ok(E),
            "tau" => Ok(2.0 * PI),
            "phi" => Ok((1.0 + 5f64.sqrt()) / 2.0),
            "inf" => Ok(f64::INFINITY),
            _ => self.perr(&format!("unknown name '{name}'")),
        }
    }

    // ----- expression parser (recursive descent over self.s / self.p)
    fn perr<T>(&mut self, m: &str) -> R<T> {
        let s: String = self.s.iter().collect();
        self.p = self.s.len() + 2;
        Err(format!("error: {m} in '{s}'"))
    }

    fn skipws(&mut self) {
        while self.p < self.s.len() && (self.s[self.p] == ' ' || self.s[self.p] == '\t') {
            self.p += 1;
        }
    }
    fn peek(&mut self) -> Option<char> {
        self.skipws();
        self.s.get(self.p).copied()
    }
    fn at(&self, off: usize) -> Option<char> {
        self.s.get(self.p + off).copied()
    }

    fn evaluate(&mut self, text: &str) -> R<f64> {
        let (ss, sp) = (
            std::mem::replace(&mut self.s, text.chars().collect()),
            self.p,
        );
        self.p = 0;
        let r = (|| {
            let v = self.p_expr()?;
            self.skipws();
            if self.p < self.s.len() {
                let c = self.s[self.p];
                return self.perr(&format!("unexpected '{c}'"));
            }
            Ok(v)
        })();
        self.s = ss;
        self.p = sp;
        r
    }

    fn p_expr(&mut self) -> R<f64> {
        let mut v = self.p_term()?;
        loop {
            match self.peek() {
                Some('+') => {
                    self.p += 1;
                    v += self.p_term()?;
                }
                Some('-') => {
                    self.p += 1;
                    v -= self.p_term()?;
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn p_term(&mut self) -> R<f64> {
        let mut v = self.p_unary()?;
        loop {
            match self.peek() {
                Some('*') => {
                    self.p += 1;
                    v *= self.p_unary()?;
                }
                Some('/') => {
                    self.p += 1;
                    let r = self.p_unary()?;
                    if r == 0.0 {
                        return self.perr("division by zero");
                    }
                    v /= r;
                }
                Some('%') => {
                    self.p += 1;
                    let r = self.p_unary()?;
                    if r == 0.0 {
                        return self.perr("modulo by zero");
                    }
                    v %= r;
                }
                Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '(' => {
                    v *= self.p_unary()?; // implicit product: 2pi, 3(4+1)
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn p_unary(&mut self) -> R<f64> {
        match self.peek() {
            Some('-') => {
                self.p += 1;
                Ok(-self.p_unary()?)
            }
            Some('+') => {
                self.p += 1;
                self.p_unary()
            }
            _ => self.p_pow(),
        }
    }

    fn p_pow(&mut self) -> R<f64> {
        let b = self.p_post()?;
        let c = self.peek();
        if c == Some('^') || (c == Some('*') && self.at(1) == Some('*')) {
            self.p += if c == Some('^') { 1 } else { 2 };
            let e = self.p_unary()?;
            return self.dopow(b, e);
        }
        Ok(b)
    }

    fn dopow(&mut self, b: f64, e: f64) -> R<f64> {
        if b == 0.0 && e < 0.0 {
            return self.perr("division by zero");
        }
        if b < 0.0 && e != e.trunc() {
            return self.perr("negative number to a fractional power");
        }
        Ok(b.powf(e))
    }

    fn p_post(&mut self) -> R<f64> {
        let mut v = self.p_atom()?;
        while self.peek() == Some('!') && self.at(1) != Some('=') {
            self.p += 1;
            v = self.factorial(v)?;
        }
        Ok(v)
    }

    fn p_atom(&mut self) -> R<f64> {
        let c = self.peek();
        if c == Some('(') {
            self.p += 1;
            let v = self.p_expr()?;
            if self.peek() != Some(')') {
                return self.perr("missing )");
            }
            self.p += 1;
            return Ok(v);
        }
        let rest: Vec<char> = self.s[self.p.min(self.s.len())..].to_vec();
        // 0x / 0b / 0o literals
        if rest.len() > 2 && rest[0] == '0' {
            let (radix, ok): (u32, fn(char) -> bool) = match rest[1] {
                'x' | 'X' => (16, |c| c.is_ascii_hexdigit()),
                'b' | 'B' => (2, |c| c == '0' || c == '1'),
                'o' | 'O' => (8, |c| ('0'..='7').contains(&c)),
                _ => (0, |_| false),
            };
            if radix != 0 {
                let n = rest[2..].iter().take_while(|c| ok(**c)).count();
                if n > 0 {
                    let tok: String = rest[2..2 + n].iter().collect();
                    self.p += 2 + n;
                    return self.frombase(&tok, radix as f64);
                }
            }
        }
        let n = scan_number(&rest);
        if n > 0 {
            let tok: String = rest[..n].iter().collect();
            self.p += n;
            return Ok(atof(&tok));
        }
        if !rest.is_empty() && (rest[0].is_ascii_alphabetic() || rest[0] == '_') {
            let n = rest
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                .count();
            let name: String = rest[..n].iter().collect();
            self.p += n;
            if self.peek() == Some('(') {
                self.p += 1;
                let mut args: Vec<f64> = vec![];
                if self.peek() == Some(')') {
                    self.p += 1;
                } else {
                    loop {
                        args.push(self.p_expr()?);
                        match self.peek() {
                            Some(',') => {
                                self.p += 1;
                            }
                            Some(')') => {
                                self.p += 1;
                                break;
                            }
                            _ => return self.perr(&format!("expected , or ) in call to {name}")),
                        }
                    }
                }
                return self.callf(&name.to_lowercase(), &args);
            }
            return self.get_var(&name);
        }
        match c {
            None => self.perr("unexpected end of expression"),
            Some(c) => self.perr(&format!("unexpected '{c}'")),
        }
    }

    fn toang(&self, x: f64) -> f64 {
        if self.deg {
            x * PI / 180.0
        } else {
            x
        }
    }
    fn fromang(&self, x: f64) -> f64 {
        if self.deg {
            x * 180.0 / PI
        } else {
            x
        }
    }

    fn ar(&mut self, f: &str, n: usize, lo: usize, hi: usize) -> R<()> {
        if n < lo || n > hi {
            let want = if lo == hi {
                lo.to_string()
            } else {
                format!("{lo}-{hi}")
            };
            return self.perr(&format!("{f}() takes {want} argument(s), got {n}"));
        }
        Ok(())
    }

    fn factorial(&mut self, x: f64) -> R<f64> {
        if x < 0.0 || x != x.trunc() {
            return self.perr("factorial needs a whole number >= 0");
        }
        if x > 170.0 {
            return self.perr("factorial too large (use: math big fact N)");
        }
        let mut r = 1.0;
        let mut i = 2.0;
        while i <= x {
            r *= i;
            i += 1.0;
        }
        Ok(r)
    }

    fn callf(&mut self, f: &str, a: &[f64]) -> R<f64> {
        let n = a.len();
        let x = a.first().copied().unwrap_or(0.0);
        let y = a.get(1).copied().unwrap_or(0.0);
        macro_rules! arity {
            ($lo:expr, $hi:expr) => {
                self.ar(f, n, $lo, $hi)?
            };
        }
        match f {
            "sqrt" => {
                arity!(1, 1);
                if x < 0.0 {
                    return self.perr("sqrt of a negative number");
                }
                Ok(x.sqrt())
            }
            "cbrt" => {
                arity!(1, 1);
                Ok(if x < 0.0 {
                    -((-x).powf(1.0 / 3.0))
                } else {
                    x.powf(1.0 / 3.0)
                })
            }
            "root" => {
                arity!(2, 2);
                if y == 0.0 {
                    return self.perr("root index is zero");
                }
                if x < 0.0 {
                    if y == y.trunc() && y % 2.0 != 0.0 {
                        return Ok(-((-x).powf(1.0 / y)));
                    }
                    return self.perr("even root of a negative number");
                }
                Ok(x.powf(1.0 / y))
            }
            "abs" => {
                arity!(1, 1);
                Ok(x.abs())
            }
            "sign" => {
                arity!(1, 1);
                Ok(if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    0.0
                })
            }
            "floor" => {
                arity!(1, 1);
                Ok(x.floor())
            }
            "ceil" | "ceiling" => {
                arity!(1, 1);
                Ok(x.ceil())
            }
            "trunc" | "int" => {
                arity!(1, 1);
                Ok(x.trunc())
            }
            "frac" => {
                arity!(1, 1);
                Ok(x - x.trunc())
            }
            "round" => {
                arity!(1, 2);
                rnd(x, if n > 1 { y } else { 0.0 }, "half-up")
            }
            "exp" => {
                arity!(1, 1);
                Ok(x.exp())
            }
            "ln" => {
                arity!(1, 1);
                if x <= 0.0 {
                    return self.perr("ln of a non-positive number");
                }
                Ok(x.ln())
            }
            "log" => {
                arity!(1, 2);
                if x <= 0.0 {
                    return self.perr("log of a non-positive number");
                }
                if n == 2 {
                    if y <= 0.0 || y == 1.0 {
                        return self.perr("bad logarithm base");
                    }
                    return Ok(x.ln() / y.ln());
                }
                Ok(x.ln() / 10f64.ln())
            }
            "log10" | "log2" => {
                arity!(1, 1);
                if x <= 0.0 {
                    return self.perr("log of a non-positive number");
                }
                Ok(x.ln() / if f == "log10" { 10f64.ln() } else { 2f64.ln() })
            }
            "sin" => {
                arity!(1, 1);
                Ok(self.toang(x).sin())
            }
            "cos" => {
                arity!(1, 1);
                Ok(self.toang(x).cos())
            }
            "tan" => {
                arity!(1, 1);
                let t = self.toang(x);
                Ok(t.sin() / t.cos())
            }
            "asin" => {
                arity!(1, 1);
                if x.abs() > 1.0 {
                    return self.perr("asin needs -1..1");
                }
                Ok(self.fromang(x.atan2((1.0 - x * x).sqrt())))
            }
            "acos" => {
                arity!(1, 1);
                if x.abs() > 1.0 {
                    return self.perr("acos needs -1..1");
                }
                Ok(self.fromang((1.0 - x * x).sqrt().atan2(x)))
            }
            "atan" => {
                arity!(1, 1);
                Ok(self.fromang(x.atan2(1.0)))
            }
            "atan2" => {
                arity!(2, 2);
                Ok(self.fromang(x.atan2(y)))
            }
            "sinh" => {
                arity!(1, 1);
                Ok((x.exp() - (-x).exp()) / 2.0)
            }
            "cosh" => {
                arity!(1, 1);
                Ok((x.exp() + (-x).exp()) / 2.0)
            }
            "tanh" => {
                arity!(1, 1);
                if x > 20.0 {
                    return Ok(1.0);
                }
                if x < -20.0 {
                    return Ok(-1.0);
                }
                Ok((x.exp() - (-x).exp()) / (x.exp() + (-x).exp()))
            }
            "deg" => {
                arity!(1, 1);
                Ok(x * 180.0 / PI)
            }
            "rad" => {
                arity!(1, 1);
                Ok(x * PI / 180.0)
            }
            "pow" => {
                arity!(2, 2);
                self.dopow(x, y)
            }
            "hypot" => {
                arity!(2, 2);
                Ok((x * x + y * y).sqrt())
            }
            "mod" => {
                arity!(2, 2);
                if y == 0.0 {
                    return self.perr("modulo by zero");
                }
                Ok(x - y * (x / y).floor())
            }
            "fact" | "factorial" => {
                arity!(1, 1);
                self.factorial(x)
            }
            "comb" | "choose" | "ncr" => {
                arity!(2, 2);
                if x != x.trunc() || y != y.trunc() || y < 0.0 || y > x {
                    return self.perr("comb(n,k) needs whole numbers with 0 <= k <= n");
                }
                let k = if y > x - y { x - y } else { y };
                let mut r = 1.0;
                let mut i = 1.0;
                while i <= k {
                    r = r * (x - k + i) / i;
                    i += 1.0;
                }
                Ok((r + 0.5).floor())
            }
            "perm" | "npr" => {
                arity!(2, 2);
                if x != x.trunc() || y != y.trunc() || y < 0.0 || y > x {
                    return self.perr("perm(n,k) needs whole numbers with 0 <= k <= n");
                }
                let mut r = 1.0;
                let mut i = 0.0;
                while i < y {
                    r *= x - i;
                    i += 1.0;
                }
                Ok(r)
            }
            "gcd" | "lcm" => {
                arity!(2, 99);
                let mut r = a[0].abs();
                for v in &a[1..] {
                    if f == "gcd" {
                        r = gcd2(r, *v);
                    } else {
                        let s = gcd2(r, *v);
                        r = if s == 0.0 { 0.0 } else { (r / s * v).abs() };
                    }
                }
                Ok(r)
            }
            "min" | "max" | "sum" | "avg" | "mean" | "median" | "prod" => {
                arity!(1, 99);
                match f {
                    "min" => Ok(a.iter().copied().fold(a[0], f64::min)),
                    "max" => Ok(a.iter().copied().fold(a[0], f64::max)),
                    "sum" => Ok(a.iter().sum()),
                    "prod" => Ok(a.iter().product()),
                    "median" => {
                        let mut t = a.to_vec();
                        sort_f(&mut t);
                        Ok(if n % 2 == 1 {
                            t[n.div_ceil(2) - 1]
                        } else {
                            (t[n / 2 - 1] + t[n / 2]) / 2.0
                        })
                    }
                    _ => Ok(a.iter().sum::<f64>() / n as f64),
                }
            }
            "rand" => {
                arity!(0, 0);
                Ok(self.rand())
            }
            "randint" => {
                arity!(2, 2);
                if y < x {
                    return self.perr("randint(a,b) needs a <= b");
                }
                Ok(x + (self.rand() * (y - x + 1.0)).trunc())
            }
            _ => self.perr(&format!("unknown function '{f}'")),
        }
    }

    // ----- bases
    fn frombase(&mut self, s: &str, b: f64) -> R<f64> {
        let s = s.to_lowercase();
        let (neg, s) = match s.strip_prefix('-') {
            Some(r) => (true, r.to_string()),
            None => (false, s),
        };
        if s.is_empty() {
            return Err("empty number".into());
        }
        let mut v = 0.0;
        for c in s.chars() {
            if c == '_' {
                continue;
            }
            let d = DIG.find(c).map(|i| i as f64).unwrap_or(-1.0);
            if d < 0.0 || d >= b {
                return Err(format!("'{c}' is not a base {} digit in '{s}'", b as i64));
            }
            v = v * b + d;
        }
        if v > MAX_SAFE {
            return Err("number too large for base conversion (limit 2^53)".into());
        }
        Ok(if neg { -v } else { v })
    }
}

fn tobase(n: f64, b: f64) -> R<String> {
    if n != n.trunc() {
        return Err("base conversion needs a whole number".into());
    }
    if n == 0.0 {
        return Ok("0".into());
    }
    let neg = n < 0.0;
    let mut n = n.abs();
    let mut s: Vec<char> = vec![];
    while n > 0.0 {
        let d = n % b;
        s.push(DIG.chars().nth(d as usize).unwrap());
        n = (n - d) / b;
    }
    s.reverse();
    Ok(format!(
        "{}{}",
        if neg { "-" } else { "" },
        s.into_iter().collect::<String>()
    ))
}

fn rnd(x: f64, p: f64, mode: &str) -> R<f64> {
    let m = 10f64.powf(p);
    let y = atof(&format!("{:.9}", x * m));
    let r = match mode {
        "half-up" | "" => {
            if y >= 0.0 {
                (y + 0.5).floor()
            } else {
                -((-y + 0.5).floor())
            }
        }
        "half-even" => {
            let mut r = (y + 0.5).floor();
            if (y - y.floor() - 0.5).abs() < 1e-9 && r % 2.0 != 0.0 {
                r -= 1.0;
            }
            r
        }
        "up" | "ceil" => y.ceil(),
        "down" | "floor" => y.floor(),
        "trunc" => y.trunc(),
        _ => {
            return Err(format!(
                "unknown rounding mode '{mode}' (half-up, half-even, up, down, trunc)"
            ))
        }
    };
    Ok(r / m)
}

// -------------------------------------------------------- command handlers --

struct Args {
    pos: Vec<String>,
    opt: HashMap<&'static str, String>,
    flag: Vec<&'static str>,
}

impl Args {
    fn np(&self) -> usize {
        self.pos.len()
    }
    fn p(&self, i: usize) -> &str {
        self.pos.get(i - 1).map(String::as_str).unwrap_or("")
    }
    fn has(&self, f: &str) -> bool {
        self.flag.contains(&f)
    }
    fn o(&self, k: &str) -> &str {
        self.opt.get(k).map(String::as_str).unwrap_or("")
    }
}

fn parse_args(rest: &[String]) -> R<Args> {
    let vopt: [(&str, &'static str); 12] = [
        ("-f", "--file"),
        ("--file", "--file"),
        ("-c", "--col"),
        ("--col", "--col"),
        ("-d", "--delim"),
        ("--delim", "--delim"),
        ("-b", "--bins"),
        ("--bins", "--bins"),
        ("--width", "--width"),
        ("--height", "--height"),
        ("--var", "--var"),
        ("--mode", "--mode"),
    ];
    let mut a = Args {
        pos: vec![],
        opt: HashMap::new(),
        flag: vec![],
    };
    let mut i = 0;
    while i < rest.len() {
        let w = rest[i].as_str();
        if let Some((_, key)) = vopt.iter().find(|(k, _)| *k == w) {
            if i + 1 >= rest.len() {
                return Err(format!("option {w} needs a value"));
            }
            i += 1;
            a.opt.insert(key, rest[i].clone());
        } else if w == "--per" {
            if i + 1 >= rest.len() {
                return Err(format!("option {w} needs a value"));
            }
            i += 1;
            a.opt.insert("--per", rest[i].clone());
        } else if let Some(f) = ["--json", "--schedule", "--list", "--clear", "--count"]
            .iter()
            .find(|f| **f == w)
        {
            a.flag.push(f);
        } else {
            a.pos.push(rest[i].clone());
        }
        i += 1;
    }
    Ok(a)
}

fn pctnum(c: &mut Ctx, s: &str) -> R<f64> {
    c.evaluate(s.strip_suffix('%').unwrap_or(s))
}

fn needint(c: &mut Ctx, s: &str, lo: f64) -> R<f64> {
    let v = c.evaluate(s)?;
    if v != v.trunc() || v < lo {
        return Err(format!("need a whole number >= {}, got '{s}'", c.fmt(lo)));
    }
    if v > MAX_SAFE {
        return Err("number too large (limit 2^53)".into());
    }
    Ok(v)
}

fn is_prime(n: u64) -> bool {
    if n < 2 {
        return false;
    }
    if n < 4 {
        return true;
    }
    if n % 2 == 0 || n % 3 == 0 {
        return false;
    }
    let mut i = 5u64;
    while i * i <= n {
        if n % i == 0 || n % (i + 2) == 0 {
            return false;
        }
        i += 6;
    }
    true
}

fn do_calc(c: &mut Ctx, args: &[String]) -> R<()> {
    let expr = args.join(" ");
    if expr.trim().is_empty() {
        return Err("usage: math calc EXPRESSION   (try: math help)".into());
    }
    let chars: Vec<char> = expr.chars().collect();
    let mut i = 0;
    while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
        i += 1;
    }
    let st = i;
    let mut name = String::new();
    let mut body = expr.clone();
    if i < chars.len() && (chars[i].is_ascii_alphabetic() || chars[i] == '_') {
        while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
            i += 1;
        }
        let en = i;
        while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }
        if i + 1 < chars.len() && chars[i] == '=' && chars[i + 1] != '=' {
            name = chars[st..en].iter().collect();
            body = chars[i + 1..].iter().collect();
        }
    }
    let v = c.evaluate(&body)?;
    if !name.is_empty() {
        c.set_var(&name, v)?;
    }
    c.vars.insert("ans".into(), v);
    c.save_vars();
    pr!(
        "{}{}",
        if name.is_empty() {
            String::new()
        } else {
            format!("{name} = ")
        },
        c.fmt(v)
    );
    Ok(())
}

fn getdata(c: &mut Ctx, a: &Args, from: usize) -> R<Vec<f64>> {
    let mut d = vec![];
    for i in from..=a.np() {
        for t in split_runs(a.p(i), &[' ', ',', ';', '\t']) {
            if t.is_empty() {
                continue;
            }
            d.push(if isnum(&t) { atof(&t) } else { c.evaluate(&t)? });
        }
    }
    let file = a.o("--file");
    if !file.is_empty() {
        let col = (atof(a.o("--col")).max(1.0)) as usize;
        let text = fs::read_to_string(file).unwrap_or_default();
        let delim = a.o("--delim");
        for line in text.lines() {
            let mut f: Vec<String> = if delim.is_empty() {
                split_runs(line, &[' ', '\t', ',', ';'])
            } else {
                line.split(delim).map(str::to_string).collect()
            };
            if delim.is_empty() && !f.is_empty() && f[0].is_empty() {
                f.remove(0);
            }
            let v = f
                .get(col - 1)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            if isnum(&v) {
                d.push(atof(&v));
            }
        }
    }
    if d.is_empty() {
        return Err(
            "no numbers to work with (give numbers, or --file FILE [--col N] [--delim C])".into(),
        );
    }
    Ok(d)
}

fn percentile(d: &[f64], p: f64) -> f64 {
    let n = d.len();
    let rank = p / 100.0 * (n as f64 - 1.0);
    let lo = rank.trunc();
    let fr = rank - lo;
    let lo = lo as usize;
    if lo + 2 > n {
        return d[n - 1];
    }
    d[lo] + (d[lo + 1] - d[lo]) * fr
}

fn do_stats(c: &mut Ctx, a: &Args, what: &str) -> R<()> {
    let mut d = getdata(c, a, 1)?;
    sort_f(&mut d);
    let n = d.len();
    let sum: f64 = d.iter().sum();
    let mean = sum / n as f64;
    let (min, max) = (d[0], d[n - 1]);
    let range = max - min;
    let median = percentile(&d, 50.0);
    let (q1, q3) = (percentile(&d, 25.0), percentile(&d, 75.0));
    let ss: f64 = d.iter().map(|x| (x - mean).powi(2)).sum();
    let pvar = ss / n as f64;
    let var = if n > 1 { ss / (n as f64 - 1.0) } else { 0.0 };
    let (sd, psd) = (var.sqrt(), pvar.sqrt());
    let key = |x: f64| format_g(x, 12);
    let mut freq: HashMap<String, usize> = HashMap::new();
    let mut best = 0;
    for x in &d {
        let e = freq.entry(key(*x)).or_insert(0);
        *e += 1;
        best = best.max(*e);
    }
    let mode = if best > 1 {
        let mut seen: Vec<String> = vec![];
        let mut parts: Vec<String> = vec![];
        for x in &d {
            let k = key(*x);
            if freq[&k] == best && !seen.contains(&k) {
                seen.push(k);
                parts.push(c.fmt(*x));
            }
        }
        parts.join(", ")
    } else {
        "none".into()
    };
    let f = |x: f64| c.fmt(x);
    match what {
        "sum" => pr!("{}", f(sum)),
        "mean" => pr!("{}", f(mean)),
        "median" => pr!("{}", f(median)),
        "min" => pr!("{}", f(min)),
        "max" => pr!("{}", f(max)),
        "count" => pr!("{n}"),
        "range" => pr!("{}", f(range)),
        "mode" => pr!("{mode}"),
        "var" => pr!("{}", f(var)),
        "pvar" => pr!("{}", f(pvar)),
        "stddev" => pr!("{}", f(sd)),
        "pstddev" => pr!("{}", f(psd)),
        _ if a.has("--json") => {
            pr!(
                "{{\"count\": {n}, \"sum\": {}, \"mean\": {}, \"median\": {}, \"min\": {}, \"max\": {}, \"range\": {}, \"q1\": {}, \"q3\": {}, \"variance\": {}, \"stddev\": {}, \"pop_variance\": {}, \"pop_stddev\": {}, \"mode\": \"{mode}\"}}",
                f(sum), f(mean), f(median), f(min), f(max), f(range), f(q1), f(q3), f(var), f(sd), f(pvar), f(psd)
            );
        }
        _ => {
            pr!("count      {n}");
            pr!("sum        {}", f(sum));
            pr!("mean       {}", f(mean));
            pr!("median     {}", f(median));
            pr!("mode       {mode}");
            pr!("min        {}", f(min));
            pr!("max        {}", f(max));
            pr!("range      {}", f(range));
            pr!("q1         {}", f(q1));
            pr!("q3         {}", f(q3));
            pr!("variance   {}   (sample; population {})", f(var), f(pvar));
            pr!("stddev     {}   (sample; population {})", f(sd), f(psd));
        }
    }
    Ok(())
}

fn do_hist(c: &mut Ctx, a: &Args) -> R<()> {
    let mut d = getdata(c, a, 1)?;
    sort_f(&mut d);
    let mut bins = if a.o("--bins").is_empty() {
        10.0
    } else {
        atof(a.o("--bins"))
    };
    if bins < 1.0 {
        bins = 10.0;
    }
    let width = if a.o("--width").is_empty() {
        40.0
    } else {
        atof(a.o("--width"))
    };
    let (lo, mut hi) = (d[0], d[d.len() - 1]);
    if hi == lo {
        hi = lo + 1.0;
        bins = 1.0;
    }
    let nb = bins.trunc() as usize;
    let w = (hi - lo) / bins;
    let mut cnt = vec![0usize; nb + 1];
    for x in &d {
        let mut b = ((x - lo) / w).trunc() as usize + 1;
        if b > nb {
            b = nb;
        }
        cnt[b] += 1;
    }
    let mx = *cnt.iter().max().unwrap_or(&1) as f64;
    for (b, &n) in cnt.iter().enumerate().take(nb + 1).skip(1) {
        let lab = format!(
            "[{}, {}{}",
            c.fmt(lo + (b as f64 - 1.0) * w),
            c.fmt(lo + b as f64 * w),
            if b == nb { "]" } else { ")" }
        );
        let bar = "#".repeat((n as f64 / mx * width + 0.5).trunc() as usize);
        pr!("{} {} {}", padr(&lab, 26), padr(&bar, width as usize), n);
    }
    Ok(())
}

fn do_spark(c: &mut Ctx, a: &Args) -> R<()> {
    let d = getdata(c, a, 1)?;
    let sp: Vec<char> = "▁▂▃▄▅▆▇█".chars().collect();
    let lo = d.iter().copied().fold(d[0], f64::min);
    let hi = d.iter().copied().fold(d[0], f64::max);
    let line: String = d
        .iter()
        .map(|x| {
            let idx = if hi == lo {
                4
            } else {
                ((x - lo) / (hi - lo) * 7.0 + 0.5).trunc() as usize + 1
            };
            sp[idx - 1]
        })
        .collect();
    pr!("{line}");
    Ok(())
}

fn do_conv(c: &mut Ctx, a: &Args) -> R<()> {
    let u = Units::new();
    if a.has("--list") || (a.np() == 1 && a.p(1) == "list") {
        for (cat, names) in &u.cats {
            pr!("{}{}", padr(cat, 12), names);
        }
        return Ok(());
    }
    let usage = "usage: math conv VALUE FROM TO   (math conv --list shows units)";
    let rest: Vec<&String> = a.pos.iter().filter(|s| s.to_lowercase() != "to").collect();
    let (val, from, to);
    if rest.len() == 2 {
        let tok: Vec<char> = rest[0].chars().collect();
        let sign = usize::from(!tok.is_empty() && (tok[0] == '+' || tok[0] == '-'));
        let n = scan_number(&tok[sign..]);
        if n == 0 {
            return Err(usage.into());
        }
        val = atof(&tok[..sign + n].iter().collect::<String>());
        from = tok[sign + n..].iter().collect::<String>();
        to = rest[1].clone();
        if from.is_empty() {
            return Err(usage.into());
        }
    } else if rest.len() == 3 {
        val = c.evaluate(rest[0])?;
        from = rest[1].clone();
        to = rest[2].clone();
    } else {
        return Err(usage.into());
    }
    let uf = u.lookup(&from).ok_or(format!("unknown unit: {from}"))?;
    let ut = u.lookup(&to).ok_or(format!("unknown unit: {to}"))?;
    let (cf, ct) = (&u.uc[&uf], &u.uc[&ut]);
    if cf != ct {
        return Err(format!("cannot convert {cf} ({from}) to {ct} ({to})"));
    }
    if cf == "temperature" {
        pr!("{}", c.fmt(from_kelvin(to_kelvin(val, &uf), &ut)));
    } else {
        pr!("{}", c.fmt(val * u.uf[&uf] / u.uf[&ut]));
    }
    Ok(())
}

fn parseint_auto(c: &mut Ctx, s: &str) -> R<f64> {
    let l = s.to_lowercase();
    let (neg, l) = match l.strip_prefix('-') {
        Some(r) => ("-", r.to_string()),
        None => ("", l),
    };
    if let Some(r) = l.strip_prefix("0x") {
        return c.frombase(&format!("{neg}{r}"), 16.0);
    }
    if let Some(r) = l.strip_prefix("0b") {
        return c.frombase(&format!("{neg}{r}"), 2.0);
    }
    if let Some(r) = l.strip_prefix("0o") {
        return c.frombase(&format!("{neg}{r}"), 8.0);
    }
    c.frombase(&format!("{neg}{l}"), 10.0)
}

fn do_base(c: &mut Ctx, a: &Args) -> R<()> {
    let (v, to);
    if a.np() == 2 {
        v = parseint_auto(c, a.p(1))?;
        to = atof(a.p(2));
    } else if a.np() == 3 {
        let from = atof(a.p(2));
        to = atof(a.p(3));
        if !(2.0..=36.0).contains(&from) {
            return Err("base must be 2..36".into());
        }
        v = c.frombase(a.p(1), from)?;
    } else {
        return Err(
            "usage: math base NUMBER [FROM] TO     e.g. math base ff 16 2, math base 0xff 10"
                .into(),
        );
    }
    if !(2.0..=36.0).contains(&to) || to != to.trunc() {
        return Err("base must be 2..36".into());
    }
    pr!("{}", tobase(v, to)?);
    Ok(())
}

fn do_radix(c: &mut Ctx, a: &Args, kind: &str) -> R<()> {
    if a.np() != 1 {
        return Err(format!("usage: math {kind} NUMBER"));
    }
    let v = parseint_auto(c, a.p(1))?;
    let (b, p) = match kind {
        "hex" => (16.0, "0x"),
        "bin" => (2.0, "0b"),
        "oct" => (8.0, "0o"),
        _ => (10.0, ""),
    };
    let s = tobase(v, b)?;
    if v < 0.0 {
        pr!("-{p}{}", &s[1..]);
    } else {
        pr!("{p}{s}");
    }
    Ok(())
}

fn human(c: &Ctx, sec: f64) -> String {
    let neg = sec < 0.0;
    let mut sec = sec.abs();
    let d = (sec / 86400.0).trunc();
    sec -= d * 86400.0;
    let h = (sec / 3600.0).trunc();
    sec -= h * 3600.0;
    let m = (sec / 60.0).trunc();
    sec -= m * 60.0;
    let mut out = String::new();
    if d != 0.0 {
        out += &format!("{}d ", d as i64);
    }
    if h != 0.0 {
        out += &format!("{}h ", h as i64);
    }
    if m != 0.0 {
        out += &format!("{}m ", m as i64);
    }
    if sec != 0.0 || out.is_empty() {
        out += &format!("{}s ", c.fmt(sec));
    }
    format!(
        "{}{}",
        if neg { "-" } else { "" },
        out.trim_end_matches(' ')
    )
}

fn parse_duration(s0: &str) -> R<f64> {
    let s: String = s0
        .to_lowercase()
        .chars()
        .filter(|c| *c != ' ' && *c != ',')
        .collect();
    let is_clock = {
        let parts: Vec<&str> = s.split(':').collect();
        let digits = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
        let last_ok = |p: &str| match p.split_once('.') {
            Some((i, f)) => digits(i) && digits(f),
            None => digits(p),
        };
        parts.len() > 1
            && parts[..parts.len() - 1].iter().all(|p| digits(p))
            && last_ok(parts[parts.len() - 1])
    };
    if is_clock {
        return Ok(s.split(':').fold(0.0, |t, p| t * 60.0 + atof(p)));
    }
    if isnum(&s) {
        return Ok(atof(&s));
    }
    const UNITS: [&str; 27] = [
        "milliseconds",
        "millisecond",
        "microseconds",
        "microsecond",
        "weeks",
        "week",
        "days",
        "day",
        "hours",
        "hour",
        "hrs",
        "hr",
        "minutes",
        "minute",
        "mins",
        "min",
        "seconds",
        "second",
        "secs",
        "sec",
        "ms",
        "us",
        "w",
        "d",
        "h",
        "m",
        "s",
    ];
    let err = || format!("cannot read duration '{s0}' (try 1h30m, 2d 3h, 90, 1:30:00)");
    let mut rest: &str = &s;
    let mut total = 0.0;
    while !rest.is_empty() {
        let b = rest.as_bytes();
        let mut i = 0;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let mut end = i;
        if i < b.len() && b[i] == b'.' {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 {
                end = j;
            }
        }
        if end == 0 || (end == i && i == 0) {
            return Err(err());
        }
        let num = atof(&rest[..end]);
        let tail = &rest[end..];
        let unit = UNITS
            .iter()
            .filter(|u| tail.starts_with(**u))
            .max_by_key(|u| u.len())
            .ok_or_else(err)?;
        total += if unit.starts_with("milli") || *unit == "ms" {
            num / 1000.0
        } else if unit.starts_with("micro") || *unit == "us" {
            num / 1e6
        } else if unit.starts_with('w') {
            num * 604800.0
        } else if unit.starts_with('d') {
            num * 86400.0
        } else if unit.starts_with('h') {
            num * 3600.0
        } else if unit.starts_with('m') {
            num * 60.0
        } else {
            num
        };
        rest = &tail[unit.len()..];
    }
    Ok(total)
}

fn do_time(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 1 {
        return Err("usage: math time DURATION   e.g. 3725, 1h30m, 2d 3h, 1:30:00".into());
    }
    let sec = parse_duration(&a.pos.concat())?;
    pr!("{} seconds = {}", c.fmt(sec), human(c, sec));
    Ok(())
}

fn do_round(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 1 {
        return Err("usage: math round X [PLACES] [--mode half-up|half-even|up|down|trunc]".into());
    }
    let places = if a.np() >= 2 {
        c.evaluate(a.p(2))?
    } else {
        0.0
    };
    if places != places.trunc() {
        return Err("places must be a whole number".into());
    }
    let mode = if !a.o("--mode").is_empty() {
        a.o("--mode").to_string()
    } else if a.np() >= 3 {
        a.p(3).to_string()
    } else {
        "half-up".into()
    };
    let x = c.evaluate(a.p(1))?;
    pr!("{}", c.fmt(rnd(x, places, &mode)?));
    Ok(())
}

fn do_sigfig(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 2 {
        return Err("usage: math sigfig X DIGITS".into());
    }
    let x = c.evaluate(a.p(1))?;
    let n = c.evaluate(a.p(2))?;
    if n < 1.0 {
        return Err("DIGITS must be at least 1".into());
    }
    pr!("{}", format_g(x, n as usize));
    Ok(())
}

fn do_percent(c: &mut Ctx, a: &Args) -> R<()> {
    let np = a.np();
    let sub = a.p(1).to_string();
    if np == 3 && a.p(2).to_lowercase() == "of" {
        let v = pctnum(c, a.p(1))? / 100.0 * c.evaluate(a.p(3))?;
        pr!("{}", c.fmt(v));
        return Ok(());
    }
    if np == 3 && sub == "ratio" {
        let v = c.evaluate(a.p(2))? / c.evaluate(a.p(3))? * 100.0;
        pr!("{}%", c.fmt(v));
        return Ok(());
    }
    if np == 3 && sub == "change" {
        let (x, y) = (c.evaluate(a.p(2))?, c.evaluate(a.p(3))?);
        if x == 0.0 {
            return Err("cannot compute a change from zero".into());
        }
        let z = (y - x) / x.abs() * 100.0;
        pr!("{}{}%", if z > 0.0 { "+" } else { "" }, c.fmt(z));
        return Ok(());
    }
    if np == 3 && (sub == "add" || sub == "sub") {
        let x = c.evaluate(a.p(2))?;
        let p = pctnum(c, a.p(3))? / 100.0;
        pr!(
            "{}",
            c.fmt(x * if sub == "add" { 1.0 + p } else { 1.0 - p })
        );
        return Ok(());
    }
    if np == 3 && sub == "reverse" {
        let z = 1.0 + pctnum(c, a.p(3))? / 100.0;
        if z == 0.0 {
            return Err("cannot reverse a -100% change".into());
        }
        let x = c.evaluate(a.p(2))?;
        pr!("{}", c.fmt(x / z));
        return Ok(());
    }
    if (np == 3 || np == 4) && sub == "tip" {
        let x = c.evaluate(a.p(2))?;
        let y = pctnum(c, a.p(3))?;
        let z = if np == 4 { c.evaluate(a.p(4))? } else { 1.0 };
        if z < 1.0 {
            return Err("split must be at least 1".into());
        }
        pr!("tip      {}", fixed(x * y / 100.0, 2));
        pr!("total    {}", fixed(x * (1.0 + y / 100.0), 2));
        if z > 1.0 {
            pr!("per person {}", fixed(x * (1.0 + y / 100.0) / z, 2));
        }
        return Ok(());
    }
    Err("usage: math percent 15 of 200 | ratio A B | change OLD NEW | add X P | sub X P | reverse X P | tip BILL P [SPLIT]".into())
}

fn do_loan(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 3 {
        return Err("usage: math loan AMOUNT RATE% YEARS [PAYMENTS_PER_YEAR] [--schedule]".into());
    }
    let p0 = c.evaluate(a.p(1))?;
    let rate_year = pctnum(c, a.p(2))?;
    let yrs = c.evaluate(a.p(3))?;
    let mut m = if a.np() >= 4 {
        c.evaluate(a.p(4))?
    } else {
        12.0
    };
    if !a.o("--per").is_empty() {
        m = atof(a.o("--per"));
    }
    if p0 <= 0.0 || yrs <= 0.0 || m <= 0.0 {
        return Err("amount, years and payments per year must be positive".into());
    }
    let n = (yrs * m + 0.5).trunc();
    let r = rate_year / 100.0 / m;
    let pay = if r == 0.0 {
        p0 / n
    } else {
        p0 * r / (1.0 - (1.0 + r).powf(-n))
    };
    let total = pay * n;
    if a.has("--schedule") {
        pr!(
            "{}{}{}{}{}",
            pad("#", 5),
            pad("payment", 14),
            pad("interest", 14),
            pad("principal", 14),
            pad("balance", 16)
        );
        let mut bal = p0;
        for i in 1..=(n as u64) {
            let intr = bal * r;
            let prin = pay - intr;
            bal -= prin;
            if i == n as u64 || bal < 0.005 {
                bal = if bal < 0.005 && bal > -0.005 {
                    0.0
                } else {
                    bal
                };
            }
            pr!(
                "{}{}{}{}{}",
                pad(&i.to_string(), 5),
                pad(&money(pay), 14),
                pad(&money(intr), 14),
                pad(&money(prin), 14),
                pad(&money(bal), 16)
            );
        }
        return Ok(());
    }
    pr!("payment         {}", money(pay));
    pr!("payments        {}", n as i64);
    pr!("total paid      {}", money(total));
    pr!("total interest  {}", money(total - p0));
    Ok(())
}

fn do_afford(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 3 {
        return Err("usage: math afford PAYMENT RATE% YEARS [PAYMENTS_PER_YEAR]".into());
    }
    let pay = c.evaluate(a.p(1))?;
    let rate_year = pctnum(c, a.p(2))?;
    let yrs = c.evaluate(a.p(3))?;
    let m = if a.np() >= 4 {
        c.evaluate(a.p(4))?
    } else {
        12.0
    };
    let n = (yrs * m + 0.5).trunc();
    let r = rate_year / 100.0 / m;
    let p0 = if r == 0.0 {
        pay * n
    } else {
        pay * (1.0 - (1.0 + r).powf(-n)) / r
    };
    pr!("affordable amount  {}", money(p0));
    pr!("total paid         {}", money(pay * n));
    Ok(())
}

fn do_interest(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 3 {
        return Err("usage: math interest PRINCIPAL RATE% YEARS [simple|continuous|annual|quarterly|monthly|daily|N]".into());
    }
    let p0 = c.evaluate(a.p(1))?;
    let rate = pctnum(c, a.p(2))? / 100.0;
    let yrs = c.evaluate(a.p(3))?;
    let kind = if a.np() >= 4 {
        a.p(4).to_lowercase()
    } else {
        "annual".into()
    };
    let fv = match kind.as_str() {
        "simple" => p0 * (1.0 + rate * yrs),
        "continuous" => p0 * (rate * yrs).exp(),
        k => {
            let n = match k {
                "annual" | "yearly" => 1.0,
                "semiannual" => 2.0,
                "quarterly" => 4.0,
                "monthly" => 12.0,
                "weekly" => 52.0,
                "daily" => 365.0,
                _ => c.evaluate(k)?,
            };
            if n <= 0.0 {
                return Err("compounding periods must be positive".into());
            }
            p0 * (1.0 + rate / n).powf(n * yrs)
        }
    };
    pr!("final amount     {}", money(fv));
    pr!("interest earned  {}", money(fv - p0));
    Ok(())
}

fn do_invest(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 4 {
        return Err("usage: math invest INITIAL MONTHLY RATE% YEARS".into());
    }
    let p0 = c.evaluate(a.p(1))?;
    let mo = c.evaluate(a.p(2))?;
    let rate = pctnum(c, a.p(3))? / 100.0;
    let yrs = c.evaluate(a.p(4))?;
    let r = rate / 12.0;
    let n = (yrs * 12.0 + 0.5).trunc();
    let fv = if r == 0.0 {
        p0 + mo * n
    } else {
        p0 * (1.0 + r).powf(n) + mo * ((1.0 + r).powf(n) - 1.0) / r
    };
    let contrib = p0 + mo * n;
    pr!("final value  {}", money(fv));
    pr!("contributed  {}", money(contrib));
    pr!("growth       {}", money(fv - contrib));
    Ok(())
}

fn do_cagr(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 3 {
        return Err("usage: math cagr START END YEARS".into());
    }
    let (s, e, y) = (
        c.evaluate(a.p(1))?,
        c.evaluate(a.p(2))?,
        c.evaluate(a.p(3))?,
    );
    if s <= 0.0 || e <= 0.0 || y <= 0.0 {
        return Err("START, END and YEARS must be positive".into());
    }
    let v = (e / s).powf(1.0 / y) - 1.0;
    pr!("{}%", c.fmt(if v > -2.0 { v * 100.0 } else { 0.0 }));
    Ok(())
}

fn do_double(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 1 {
        return Err("usage: math double RATE%".into());
    }
    let rate = pctnum(c, a.p(1))?;
    if rate <= 0.0 {
        return Err("rate must be positive".into());
    }
    pr!(
        "{} years to double  (rule of 72: {})",
        c.fmt(2f64.ln() / (1.0 + rate / 100.0).ln()),
        c.fmt(72.0 / rate)
    );
    Ok(())
}

fn do_isprime(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 1 {
        return Err("usage: math isprime N".into());
    }
    let n = needint(c, a.p(1), 0.0)? as u64;
    if is_prime(n) {
        pr!("yes, {n} is prime");
    } else {
        pr!("no, {n} is not prime");
        c.exit_code = 1;
    }
    Ok(())
}

fn do_primes(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 1 || a.np() > 2 {
        return Err("usage: math primes N   |   math primes LOW HIGH".into());
    }
    let (lo, hi) = if a.np() == 1 {
        (2u64, needint(c, a.p(1), 0.0)? as u64)
    } else {
        (
            needint(c, a.p(1), 0.0)? as u64,
            needint(c, a.p(2), 0.0)? as u64,
        )
    };
    if hi > 5_000_000 {
        return Err("primes limit is 5000000 (use isprime / factor for single numbers)".into());
    }
    let mut sieve = vec![false; hi as usize + 1];
    let mut i = 2u64;
    while i * i <= hi {
        if !sieve[i as usize] {
            let mut j = i * i;
            while j <= hi {
                sieve[j as usize] = true;
                j += i;
            }
        }
        i += 1;
    }
    let (mut cnt, mut line) = (0, String::new());
    for i in lo.max(2)..=hi {
        if !sieve[i as usize] {
            cnt += 1;
            if !line.is_empty() {
                line.push(' ');
            }
            line += &i.to_string();
            if line.len() > 70 {
                pr!("{line}");
                line.clear();
            }
        }
    }
    if !line.is_empty() {
        pr!("{line}");
    }
    if a.has("--count") || cnt == 0 {
        pr!("({cnt} primes)");
    }
    Ok(())
}

fn do_nextprime(c: &mut Ctx, a: &Args, dir: i64) -> R<()> {
    if a.np() != 1 {
        return Err(format!(
            "usage: math {} N",
            if dir > 0 { "nextprime" } else { "prevprime" }
        ));
    }
    let mut n = needint(c, a.p(1), 0.0)? as i64 + dir;
    while n >= 2 && !is_prime(n as u64) {
        n += dir;
    }
    if n < 2 {
        return Err("no prime below that".into());
    }
    pr!("{n}");
    Ok(())
}

fn do_factor(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 1 {
        return Err("usage: math factor N".into());
    }
    let orig = needint(c, a.p(1), 1.0)? as u64;
    let mut n = orig;
    if n == 1 {
        pr!("1 = 1");
        return Ok(());
    }
    let mut out: Vec<String> = vec![];
    let mut p = 2u64;
    while p * p <= n {
        let mut e = 0;
        while n % p == 0 {
            n /= p;
            e += 1;
        }
        if e > 0 {
            out.push(if e > 1 {
                format!("{p}^{e}")
            } else {
                p.to_string()
            });
        }
        p += if p == 2 { 1 } else { 2 };
    }
    if n > 1 {
        out.push(n.to_string());
    }
    pr!("{orig} = {}", out.join(" * "));
    Ok(())
}

fn do_gcdlcm(c: &mut Ctx, a: &Args, kind: &str) -> R<()> {
    if a.np() < 2 {
        return Err(format!("usage: math {kind} A B [C ...]"));
    }
    let mut r = needint(c, a.p(1), 0.0)?;
    for i in 2..=a.np() {
        let v = needint(c, a.p(i), 0.0)?;
        if kind == "gcd" {
            r = gcd_u(r as u64, v as u64) as f64;
        } else {
            let s = gcd_u(r as u64, v as u64) as f64;
            r = if s == 0.0 { 0.0 } else { r / s * v };
        }
    }
    pr!("{}", c.fmt(r));
    Ok(())
}

fn do_divisors(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 1 {
        return Err("usage: math divisors N".into());
    }
    let n = needint(c, a.p(1), 1.0)? as u64;
    let mut d: Vec<u64> = vec![];
    let mut i = 1u64;
    while i * i <= n {
        if n % i == 0 {
            d.push(i);
            if i * i != n {
                d.push(n / i);
            }
        }
        i += 1;
    }
    d.sort_unstable();
    pr!(
        "{}",
        d.iter().map(u64::to_string).collect::<Vec<_>>().join(" ")
    );
    pr!(
        "({} divisors, sum {})",
        d.len(),
        c.fmt(d.iter().sum::<u64>() as f64)
    );
    Ok(())
}

fn do_totient(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 1 {
        return Err("usage: math totient N".into());
    }
    let n = needint(c, a.p(1), 1.0)? as u64;
    let (mut m, mut r, mut p) = (n, n, 2u64);
    while p * p <= m {
        if m % p == 0 {
            while m % p == 0 {
                m /= p;
            }
            r -= r / p;
        }
        p += 1;
    }
    if m > 1 {
        r -= r / m;
    }
    pr!("{}", c.fmt(r as f64));
    Ok(())
}

fn do_big(c: &mut Ctx, a: &Args) -> R<()> {
    let op = a.p(1).to_string();
    if op == "fact" {
        if a.np() != 2 {
            return Err("usage: math big fact N".into());
        }
        let x = needint(c, a.p(2), 0.0)?;
        if x > 5000.0 {
            return Err("factorial limit is 5000".into());
        }
        let mut r = "1".to_string();
        for i in 2..=(x as u64) {
            r = bmul(&r, &i.to_string());
        }
        pr!("{r}");
        return Ok(());
    }
    if op == "fib" {
        if a.np() != 2 {
            return Err("usage: math big fib N".into());
        }
        let x = needint(c, a.p(2), 0.0)?;
        if x > 20000.0 {
            return Err("fibonacci limit is 20000".into());
        }
        let (mut p, mut q) = ("0".to_string(), "1".to_string());
        for _ in 0..(x as u64) {
            let t = badd(&p, &q);
            p = q;
            q = t;
        }
        pr!("{p}");
        return Ok(());
    }
    if a.np() < 3 {
        return Err("usage: math big add|sub|mul|div|mod|pow|cmp|gcd|modpow A B [M]   |   big fact N   |   big fib N".into());
    }
    let (sa, ma) = bsplit(a.p(2))?;
    if op == "pow" {
        let e = needint(c, a.p(3), 0.0)?;
        if e > 100000.0 {
            return Err("exponent too large".into());
        }
        let r = bpow(&ma, e as u64)?;
        pr!(
            "{}",
            bsigned(if sa < 0 && (e as u64) % 2 == 1 { -1 } else { 1 }, r)
        );
        return Ok(());
    }
    let (mut sb, mb) = bsplit(a.p(3))?;
    match op.as_str() {
        "add" | "sub" => {
            if op == "sub" {
                sb = -sb;
            }
            if sa == sb {
                pr!("{}", bsigned(sa, badd(&ma, &mb)));
            } else if bcmp(&ma, &mb) >= 0 {
                pr!("{}", bsigned(sa, bsub(&ma, &mb)));
            } else {
                pr!("{}", bsigned(sb, bsub(&mb, &ma)));
            }
        }
        "mul" => pr!("{}", bsigned(sa * sb, bmul(&ma, &mb))),
        "div" => pr!("{}", bsigned(sa * sb, bdivmod(&ma, &mb)?.0)),
        "mod" => pr!("{}", bsigned(sa, bdivmod(&ma, &mb)?.1)),
        "cmp" => {
            let r = if sa == sb {
                sa * bcmp(&ma, &mb)
            } else if ma == "0" && mb == "0" {
                0
            } else {
                sa
            };
            pr!("{r}");
        }
        "gcd" => {
            let (mut x, mut y) = (ma, mb);
            while y != "0" {
                let r = bdivmod(&x, &y)?.1;
                x = y;
                y = r;
            }
            pr!("{x}");
        }
        "modpow" => {
            if a.np() != 4 {
                return Err("usage: math big modpow BASE EXP MOD".into());
            }
            let (_, m) = bsplit(a.p(4))?;
            if m == "0" {
                return Err("modulus is zero".into());
            }
            let mut r = "1".to_string();
            let mut base = bdivmod(&ma, &m)?.1;
            let mut e = mb;
            while e != "0" {
                let (q, t) = bdivmod(&e, "2")?;
                e = q;
                if t == "1" {
                    r = bdivmod(&bmul(&r, &base), &m)?.1;
                }
                if e != "0" {
                    base = bdivmod(&bmul(&base, &base), &m)?.1;
                }
            }
            pr!("{r}");
        }
        _ => return Err(format!("unknown big operation '{op}'")),
    }
    Ok(())
}

// ---- matrices

fn mparse(c: &mut Ctx, s: &str) -> R<Mat> {
    let mut m = Mat::default();
    for row in s.split([';', '|']) {
        let t = row.trim_matches(|ch| ch == ' ' || ch == '\t');
        if t.is_empty() {
            continue;
        }
        let mut cells: Vec<f64> = vec![];
        for cell in split_runs(t, &[' ', ',', '\t']) {
            if cell.is_empty() {
                continue;
            }
            cells.push(c.evaluate(&cell)?);
        }
        if m.r > 0 && cells.len() != m.c {
            return Err("matrix rows have different lengths".into());
        }
        m.c = cells.len();
        m.d.push(cells);
        m.r += 1;
    }
    if m.r == 0 {
        return Err("empty matrix".into());
    }
    Ok(m)
}

fn mprint(c: &Ctx, m: &Mat) {
    let cell = |x: f64| c.fmt(clean(x));
    let w =
        m.d.iter()
            .flatten()
            .map(|x| cell(*x).chars().count())
            .max()
            .unwrap_or(1)
            .max(1);
    for row in &m.d {
        pr!(
            "{}",
            row.iter()
                .map(|x| pad(&cell(*x), w))
                .collect::<Vec<_>>()
                .join("  ")
        );
    }
}

fn mmul(a: &Mat, b: &Mat) -> R<Mat> {
    if a.c != b.r {
        return Err(format!(
            "cannot multiply a {}x{} matrix by a {}x{} matrix",
            a.r, a.c, b.r, b.c
        ));
    }
    let mut r = Mat::new(a.r, b.c);
    for i in 0..a.r {
        for j in 0..b.c {
            r.d[i][j] = (0..a.c).map(|k| a.d[i][k] * b.d[k][j]).sum();
        }
    }
    Ok(r)
}

/// Gauss-Jordan over the first `ncols` columns; returns (rank, determinant).
fn gauss(w: &mut Mat, ncols: usize) -> (usize, f64) {
    let (mut det, mut row, mut rank) = (1.0, 0usize, 0usize);
    let mut col = 0;
    while col < ncols && row < w.r {
        let mut p = row;
        let mut best = w.d[row][col].abs();
        for i in row + 1..w.r {
            if w.d[i][col].abs() > best {
                best = w.d[i][col].abs();
                p = i;
            }
        }
        if best < 1e-12 {
            det = 0.0;
            col += 1;
            continue;
        }
        if p != row {
            w.d.swap(p, row);
            det = -det;
        }
        let f = w.d[row][col];
        det *= f;
        for j in 0..w.c {
            w.d[row][j] /= f;
        }
        for i in 0..w.r {
            if i != row {
                let f = w.d[i][col];
                if f != 0.0 {
                    for j in 0..w.c {
                        let t = w.d[row][j];
                        w.d[i][j] -= f * t;
                    }
                }
            }
        }
        row += 1;
        rank += 1;
        col += 1;
    }
    if rank < ncols {
        det = 0.0;
    }
    (rank, det)
}

fn do_matrix(c: &mut Ctx, a: &Args) -> R<()> {
    let op = a.p(1).to_string();
    if op == "identity" || op == "eye" {
        let n = needint(c, a.p(2), 1.0)? as usize;
        let mut r = Mat::new(n, n);
        for i in 0..n {
            r.d[i][i] = 1.0;
        }
        mprint(c, &r);
        return Ok(());
    }
    if a.np() < 2 {
        return Err("usage: math matrix det|inv|transpose|trace|rank|mul|add|sub|scale|pow|solve|identity ...   (rows separated by ;  e.g. \"1 2;3 4\")".into());
    }
    if op == "scale" {
        if a.np() != 3 {
            return Err("usage: math matrix scale K MATRIX".into());
        }
        let mut m = mparse(c, a.p(3))?;
        let k = c.evaluate(a.p(2))?;
        m.d.iter_mut().flatten().for_each(|x| *x *= k);
        mprint(c, &m);
        return Ok(());
    }
    let m = mparse(c, a.p(2))?;
    match op.as_str() {
        "transpose" | "t" => {
            let mut r = Mat::new(m.c, m.r);
            for i in 0..m.r {
                for j in 0..m.c {
                    r.d[j][i] = m.d[i][j];
                }
            }
            mprint(c, &r);
        }
        "trace" => {
            if m.r != m.c {
                return Err("trace needs a square matrix".into());
            }
            pr!("{}", c.fmt((0..m.r).map(|i| m.d[i][i]).sum()));
        }
        "det" => {
            if m.r != m.c {
                return Err("determinant needs a square matrix".into());
            }
            let mut w = m.clone();
            let (_, det) = gauss(&mut w, m.c);
            pr!("{}", c.fmt(clean(det)));
        }
        "rank" => {
            let mut w = m.clone();
            pr!("{}", gauss(&mut w, m.c).0);
        }
        "inv" | "inverse" => {
            if m.r != m.c {
                return Err("inverse needs a square matrix".into());
            }
            let n = m.r;
            let mut w = Mat::new(n, 2 * n);
            for i in 0..n {
                for j in 0..n {
                    w.d[i][j] = m.d[i][j];
                    w.d[i][n + j] = if i == j { 1.0 } else { 0.0 };
                }
            }
            if gauss(&mut w, n).0 < n {
                return Err("matrix is singular (no inverse)".into());
            }
            let mut r = Mat::new(n, n);
            for i in 0..n {
                for j in 0..n {
                    r.d[i][j] = w.d[i][n + j];
                }
            }
            mprint(c, &r);
        }
        "solve" => {
            if a.np() != 3 {
                return Err(
                    "usage: math matrix solve \"A\" \"b\"      e.g. solve \"2 1;1 3\" \"5;10\""
                        .into(),
                );
            }
            let mut b = mparse(c, a.p(3))?;
            if b.c != 1 && b.r == 1 {
                let col: Vec<Vec<f64>> = b.d[0].iter().map(|x| vec![*x]).collect();
                b = Mat {
                    r: col.len(),
                    c: 1,
                    d: col,
                };
            }
            let n = m.r;
            if m.c != n {
                return Err("solve needs a square matrix A".into());
            }
            if b.r != n || b.c != 1 {
                return Err(format!("b must have {n} entries"));
            }
            let mut w = Mat::new(n, n + 1);
            for i in 0..n {
                for j in 0..n {
                    w.d[i][j] = m.d[i][j];
                }
                w.d[i][n] = b.d[i][0];
            }
            if gauss(&mut w, n).0 < n {
                return Err("no unique solution (matrix is singular)".into());
            }
            for i in 0..n {
                pr!("x{} = {}", i + 1, c.fmt(clean(w.d[i][n])));
            }
        }
        "mul" | "add" | "sub" => {
            if a.np() != 3 {
                return Err(format!("usage: math matrix {op} A B"));
            }
            let b = mparse(c, a.p(3))?;
            if op == "mul" {
                mprint(c, &mmul(&m, &b)?);
                return Ok(());
            }
            if m.r != b.r || m.c != b.c {
                return Err("matrices must have the same size".into());
            }
            let mut r = Mat::new(m.r, m.c);
            for i in 0..m.r {
                for j in 0..m.c {
                    r.d[i][j] = m.d[i][j] + if op == "add" { 1.0 } else { -1.0 } * b.d[i][j];
                }
            }
            mprint(c, &r);
        }
        "pow" => {
            if a.np() != 3 {
                return Err("usage: math matrix pow A N".into());
            }
            let n = needint(c, a.p(3), 0.0)? as u64;
            if m.r != m.c {
                return Err("pow needs a square matrix".into());
            }
            let mut r = Mat::new(m.r, m.c);
            for i in 0..m.r {
                r.d[i][i] = 1.0;
            }
            for _ in 0..n {
                r = mmul(&r, &m)?;
            }
            mprint(c, &r);
        }
        _ => return Err(format!("unknown matrix operation '{op}'")),
    }
    Ok(())
}

// ---- equations, calculus, plots

impl Ctx {
    fn fx(&mut self, x: f64) -> R<f64> {
        self.vars.insert(self.var.clone(), x);
        let e = self.fexpr.clone();
        self.evaluate(&e)
    }

    fn setup_fn(&mut self, a: &Args, s: &str) {
        self.var = if a.o("--var").is_empty() {
            "x".into()
        } else {
            a.o("--var").to_string()
        };
        let ch: Vec<char> = s.chars().collect();
        let mut found = None;
        for i in 0..ch.len().saturating_sub(2) {
            if !"=<>!".contains(ch[i]) && ch[i + 1] == '=' && ch[i + 2] != '=' {
                found = Some(i + 1);
                break;
            }
        }
        self.fexpr = match found {
            Some(eq) => format!(
                "({}) - ({})",
                ch[..eq].iter().collect::<String>(),
                ch[eq + 1..].iter().collect::<String>()
            ),
            None => s.to_string(),
        };
    }
}

fn do_solve(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 1 {
        return Err("usage: math solve \"x^2 - 4 = 0\" [LOW HIGH]   (searches LOW..HIGH, default -100..100)".into());
    }
    c.setup_fn(a, a.p(1));
    let (lo, hi) = if a.np() >= 3 {
        (c.evaluate(a.p(2))?, c.evaluate(a.p(3))?)
    } else {
        (-100.0, 100.0)
    };
    if hi <= lo {
        return Err("HIGH must be larger than LOW".into());
    }
    c.fx(lo)?; // report syntax errors with a real message
    let n = 20000;
    let mut roots: Vec<f64> = vec![];
    let add = |r: f64, roots: &mut Vec<f64>| {
        if !roots.iter().any(|k| (k - r).abs() < 1e-6 * (1.0 + r.abs())) {
            roots.push(r);
        }
    };
    let mut x0 = lo;
    let mut f0 = c.fx(x0).ok();
    let mut prev: Option<(f64, f64)> = None; // (x2, f2) when it was valid
    for i in 1..=n {
        let x1 = lo + (hi - lo) * i as f64 / n as f64;
        let f1 = c.fx(x1).ok();
        if let (Some(v0), Some(v1)) = (f0, f1) {
            if v0 == 0.0 {
                add(x0, &mut roots);
            } else if v0 * v1 < 0.0 {
                let (mut a_, mut b_, mut fa) = (x0, x1, v0);
                let mut xm = 0.0;
                for _ in 0..200 {
                    xm = (a_ + b_) / 2.0;
                    let fm = c.fx(xm).unwrap_or(0.0);
                    if fm == 0.0 || (b_ - a_) < 1e-15 * (1.0 + xm.abs()) {
                        break;
                    }
                    if fa * fm < 0.0 {
                        b_ = xm;
                    } else {
                        a_ = xm;
                        fa = fm;
                    }
                }
                add(xm, &mut roots);
            }
            // tangent roots: |f| has a local minimum that is (nearly) zero
            if let Some((x2, f2)) = prev {
                if i >= 2
                    && v0.abs() < v1.abs()
                    && v0.abs() <= f2.abs()
                    && v0 * v1 > 0.0
                    && v0 * f2 > 0.0
                    && v0 != 0.0
                {
                    let (mut a_, mut b_) = (x2, x1);
                    for _ in 0..200 {
                        let g = a_ + (b_ - a_) / 3.0;
                        let h = b_ - (b_ - a_) / 3.0;
                        if c.fx(g).unwrap_or(0.0).abs() < c.fx(h).unwrap_or(0.0).abs() {
                            b_ = h;
                        } else {
                            a_ = g;
                        }
                    }
                    let xm = (a_ + b_) / 2.0;
                    if c.fx(xm).unwrap_or(0.0).abs() < 1e-9 * (1.0 + xm.abs()) {
                        add(xm, &mut roots);
                    }
                }
            }
        }
        prev = f0.map(|v| (x0, v));
        x0 = x1;
        f0 = f1;
    }
    if f0 == Some(0.0) {
        add(x0, &mut roots);
    }
    if roots.is_empty() {
        pr!("no solutions found in [{}, {}]", c.fmt(lo), c.fmt(hi));
        c.exit_code = 1;
        return Ok(());
    }
    for r in roots {
        pr!("{} = {}", c.var, c.fmt(clean2(r)));
    }
    Ok(())
}

fn do_quad(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 3 {
        return Err("usage: math quad A B C        (solves A x^2 + B x + C = 0)".into());
    }
    let (qa, qb, qc) = (
        c.evaluate(a.p(1))?,
        c.evaluate(a.p(2))?,
        c.evaluate(a.p(3))?,
    );
    if qa == 0.0 {
        if qb == 0.0 {
            return Err("not an equation (A and B are both zero)".into());
        }
        pr!("x = {}", c.fmt(-qc / qb));
        return Ok(());
    }
    let d = qb * qb - 4.0 * qa * qc;
    if d > 0.0 {
        let s = d.sqrt();
        pr!("x1 = {}", c.fmt((-qb + s) / (2.0 * qa)));
        pr!("x2 = {}", c.fmt((-qb - s) / (2.0 * qa)));
    } else if d == 0.0 {
        pr!("x = {}   (double root)", c.fmt(-qb / (2.0 * qa)));
    } else {
        let s = (-d).sqrt() / (2.0 * qa.abs());
        pr!("x1 = {} + {}i", c.fmt(-qb / (2.0 * qa)), c.fmt(s));
        pr!("x2 = {} - {}i", c.fmt(-qb / (2.0 * qa)), c.fmt(s));
    }
    Ok(())
}

fn do_deriv(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 2 {
        return Err(
            "usage: math deriv \"EXPR\" AT        (variable x; --var NAME to change)".into(),
        );
    }
    c.setup_fn(a, a.p(1));
    let x = c.evaluate(a.p(2))?;
    let h = 1e-3 * (1.0 + x.abs());
    let d1 = (c.fx(x + h)? - c.fx(x - h)?) / (2.0 * h);
    let d2 = (c.fx(x + h / 2.0)? - c.fx(x - h / 2.0)?) / h;
    pr!("{}", c.fmt((4.0 * d2 - d1) / 3.0));
    Ok(())
}

fn do_integral(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() != 3 {
        return Err(
            "usage: math integral \"EXPR\" A B        (variable x; --var NAME to change)".into(),
        );
    }
    c.setup_fn(a, a.p(1));
    let (lo, hi) = (c.evaluate(a.p(2))?, c.evaluate(a.p(3))?);
    let n = 2000;
    let h = (hi - lo) / n as f64;
    let mut s = c.fx(lo)? + c.fx(hi)?;
    for i in 1..n {
        s += c.fx(lo + i as f64 * h)? * if i % 2 == 1 { 4.0 } else { 2.0 };
    }
    pr!("{}", c.fmt(s * h / 3.0));
    Ok(())
}

fn do_table(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 3 {
        return Err("usage: math table \"EXPR\" LOW HIGH [STEP]".into());
    }
    c.setup_fn(a, a.p(1));
    let (lo, hi) = (c.evaluate(a.p(2))?, c.evaluate(a.p(3))?);
    let st = if a.np() >= 4 {
        c.evaluate(a.p(4))?
    } else {
        1.0
    };
    if st <= 0.0 {
        return Err("STEP must be positive".into());
    }
    let mut n = 0.0;
    let mut x = lo;
    while x <= hi + st * 1e-9 {
        let y = c.fx(x)?;
        pr!(
            "{}-> {}",
            padr(&format!("{} = {}", c.var, c.fmt(x)), 18),
            c.fmt(y)
        );
        n += 1.0;
        x = lo + n * st;
    }
    Ok(())
}

fn do_plot(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 1 {
        return Err("usage: math plot \"EXPR\" [LOW HIGH] [--width 60] [--height 20]".into());
    }
    c.setup_fn(a, a.p(1));
    let (lo, hi) = if a.np() >= 3 {
        (c.evaluate(a.p(2))?, c.evaluate(a.p(3))?)
    } else {
        (-10.0, 10.0)
    };
    if hi <= lo {
        return Err("HIGH must be larger than LOW".into());
    }
    let w = if a.o("--width").is_empty() {
        60.0
    } else {
        atof(a.o("--width"))
    }
    .max(10.0) as usize;
    let h = if a.o("--height").is_empty() {
        20.0
    } else {
        atof(a.o("--height"))
    }
    .max(5.0) as usize;
    c.fx(lo)?;
    let mut ys: Vec<Option<f64>> = vec![];
    let (mut ymin, mut ymax, mut have) = (0.0f64, 0.0f64, false);
    for col in 0..w {
        let x = lo + (hi - lo) * col as f64 / (w as f64 - 1.0);
        let y = c.fx(x).ok().filter(|y| y.abs() < 1e15);
        if let Some(y) = y {
            if !have {
                ymin = y;
                ymax = y;
                have = true;
            }
            ymin = ymin.min(y);
            ymax = ymax.max(y);
        }
        ys.push(y);
    }
    if !have {
        return Err("nothing to plot in that range".into());
    }
    if ymax == ymin {
        ymax += 1.0;
        ymin -= 1.0;
    }
    let mut g = vec![vec![' '; w]; h];
    let zr = if ymin <= 0.0 && ymax >= 0.0 {
        (ymax / (ymax - ymin) * (h as f64 - 1.0) + 0.5).trunc() as usize + 1
    } else {
        0
    };
    let zc = if lo <= 0.0 && hi >= 0.0 {
        ((0.0 - lo) / (hi - lo) * (w as f64 - 1.0) + 0.5).trunc() as usize + 1
    } else {
        0
    };
    if zr > 0 {
        g[zr - 1][..w].fill('-');
    }
    if zc > 0 {
        for row in g.iter_mut() {
            row[zc - 1] = if row[zc - 1] == '-' { '+' } else { '|' };
        }
    }
    for (col, y) in ys.iter().enumerate() {
        if let Some(y) = y {
            let r = ((ymax - y) / (ymax - ymin) * (h as f64 - 1.0) + 0.5).trunc() as usize;
            g[r.min(h - 1)][col] = '*';
        }
    }
    for (r, row) in g.iter().enumerate() {
        let lab = if r == 0 {
            c.fmt(ymax)
        } else if r == h - 1 {
            c.fmt(ymin)
        } else if r + 1 == zr {
            "0".into()
        } else {
            String::new()
        };
        pr!("{} {}", pad(&lab, 10), row.iter().collect::<String>());
    }
    pr!(
        "{} {}{}",
        pad("", 10),
        padr(&c.fmt(lo), w / 2),
        pad(&c.fmt(hi), w - w / 2)
    );
    Ok(())
}

fn help() {
    for l in [
        "math: a calculator and maths toolbox for ish",
        "",
        "  math EXPRESSION                       evaluate, e.g.  math '2*(3+4)^2'   math 'sqrt(2)/2'",
        "  math calc EXPRESSION                  same; supports x = 5*2, ans, pi, e, tau, phi, 0x1F, 5!, 2pi",
        "  math set NAME EXPR | vars | unset N   variables kept between calls (math vars --clear)",
        "",
        "  Functions: sqrt cbrt root abs sign floor ceil round trunc frac exp ln log(x[,base]) log2 log10",
        "    sin cos tan asin acos atan atan2 sinh cosh tanh deg rad pow hypot mod fact comb perm gcd lcm",
        "    min max sum avg median prod rand randint.  log(x) is base 10, ln(x) is natural.",
        "    Angles are radians; set MATH_ANGLE=deg for degrees. MATH_PREC sets significant digits (12).",
        "",
        "  Statistics   math stats|sum|mean|median|mode|min|max|range|count|var|stddev|percentile P|hist|spark DATA",
        "               DATA is numbers (1,2,3 or 1 2 3) and/or  --file FILE [--col N] [--delim C]",
        "  Conversion   math conv 10 km mi | conv 5ft m | conv 100 F C | conv 2.5 GiB MB | conv --list",
        "               math base ff 16 2 | hex 255 | bin 10 | oct 8 | dec 0xff",
        "               math time 3725 | time 1h30m | time 2d 3h",
        "  Everyday     math percent 15 of 200 | ratio A B | change OLD NEW | add X P | sub X P | reverse X P | tip BILL P [N]",
        "               math round X [PLACES] [--mode half-up|half-even|up|down|trunc] | sigfig X N",
        "               math loan AMOUNT RATE% YEARS [PER_YEAR] [--schedule] | afford PAY RATE% YEARS",
        "               math interest P RATE% YEARS [simple|continuous|monthly|N] | invest INIT MONTHLY RATE% YEARS | cagr A B YEARS | double RATE%",
        "  Numbers      math isprime N | primes [LOW] HIGH | nextprime N | prevprime N | factor N | gcd A B.. | lcm A B.. | divisors N | totient N",
        "               math big add|sub|mul|div|mod|pow|cmp|gcd A B | big fact N | big fib N | big modpow B E M   (arbitrary size)",
        "  Algebra      math matrix det|inv|transpose|trace|rank|mul|add|sub|scale|pow|solve|identity ...   (rows: \"1 2;3 4\")",
        "               math solve \"x^2 = 4\" [LOW HIGH] | quad A B C | deriv \"x^2\" 3 | integral \"sin(x)\" 0 pi | table \"x^2\" 0 5",
        "  Plots        math plot \"sin(x)\" [LOW HIGH] [--width 60 --height 20] | hist DATA [--bins 10] | spark DATA",
        "",
        "  Quote anything with spaces, parentheses or * so the shell passes it as one argument.",
    ] {
        pr!("{l}");
    }
}

// -------------------------------------------------------------------- main --

fn do_set(c: &mut Ctx, a: &Args) -> R<()> {
    if a.np() < 2 {
        return Err("usage: math set NAME EXPRESSION".into());
    }
    let v = c.evaluate(&a.pos[1..].join(" "))?;
    c.set_var(a.p(1), v)?;
    c.save_vars();
    pr!("{} = {}", a.p(1), c.fmt(v));
    Ok(())
}

fn do_vars(c: &mut Ctx, a: &Args) -> R<()> {
    if a.has("--clear") {
        c.vars.clear();
        c.save_vars();
        pr!("math: variables cleared");
        return Ok(());
    }
    if c.vars.is_empty() {
        pr!("(no variables set; try: math set x 5)");
        return Ok(());
    }
    let sorted: BTreeMap<&String, &f64> = c.vars.iter().collect();
    for (k, v) in sorted {
        pr!("{k} = {}", c.fmt(*v));
    }
    Ok(())
}

fn do_unset(c: &mut Ctx, a: &Args) -> R<()> {
    for n in &a.pos {
        if c.vars.remove(n).is_none() {
            return Err(format!("no such variable: {n}"));
        }
    }
    c.save_vars();
    Ok(())
}

fn run(c: &mut Ctx, args: &[String]) -> R<()> {
    let cmd = args.first().map(String::as_str).unwrap_or("");
    if args.is_empty() || matches!(cmd, "help" | "--help" | "-h") {
        help();
        return Ok(());
    }
    if cmd == "calc" || cmd == "eval" {
        if matches!(&args[1..], [a] if matches!(a.as_str(), "help" | "--help" | "-h")) {
            help();
            return Ok(());
        }
        return do_calc(c, &args[1..]);
    }
    let a = parse_args(&args[1..])?;
    match cmd {
        "set" => do_set(c, &a),
        "vars" => do_vars(c, &a),
        "unset" => do_unset(c, &a),
        "stats" => do_stats(c, &a, ""),
        "sum" | "mean" | "median" | "min" | "max" | "count" | "range" | "mode" => {
            do_stats(c, &a, cmd)
        }
        "avg" | "average" => do_stats(c, &a, "mean"),
        "var" | "variance" => do_stats(c, &a, "var"),
        "pvar" => do_stats(c, &a, "pvar"),
        "stddev" | "stdev" | "sd" => do_stats(c, &a, "stddev"),
        "pstddev" => do_stats(c, &a, "pstddev"),
        "percentile" => {
            if a.np() < 2 && a.o("--file").is_empty() {
                return Err("usage: math percentile P DATA...".into());
            }
            let p = c.evaluate(a.p(1))?;
            if !(0.0..=100.0).contains(&p) {
                return Err("percentile must be between 0 and 100".into());
            }
            let mut d = getdata(c, &a, 2)?;
            sort_f(&mut d);
            pr!("{}", c.fmt(percentile(&d, p)));
            Ok(())
        }
        "hist" | "histogram" => do_hist(c, &a),
        "spark" | "sparkline" => do_spark(c, &a),
        "conv" | "convert" => do_conv(c, &a),
        "base" => do_base(c, &a),
        "hex" | "bin" | "oct" | "dec" => do_radix(c, &a, cmd),
        "time" | "duration" => do_time(c, &a),
        "percent" | "pct" => do_percent(c, &a),
        "round" => do_round(c, &a),
        "sigfig" => do_sigfig(c, &a),
        "loan" => do_loan(c, &a),
        "afford" => do_afford(c, &a),
        "interest" => do_interest(c, &a),
        "invest" => do_invest(c, &a),
        "cagr" => do_cagr(c, &a),
        "double" => do_double(c, &a),
        "isprime" => do_isprime(c, &a),
        "primes" => do_primes(c, &a),
        "nextprime" => do_nextprime(c, &a, 1),
        "prevprime" => do_nextprime(c, &a, -1),
        "factor" | "factors" => do_factor(c, &a),
        "gcd" | "lcm" => do_gcdlcm(c, &a, cmd),
        "divisors" => do_divisors(c, &a),
        "totient" | "phi" => do_totient(c, &a),
        "fib" => {
            let b = Args {
                pos: vec!["fib".into(), a.p(1).to_string()],
                opt: HashMap::new(),
                flag: vec![],
            };
            do_big(c, &b)
        }
        "big" => do_big(c, &a),
        "matrix" | "mat" => do_matrix(c, &a),
        "solve" => do_solve(c, &a),
        "quad" => do_quad(c, &a),
        "deriv" | "diff" => do_deriv(c, &a),
        "integral" | "integrate" => do_integral(c, &a),
        "table" => do_table(c, &a),
        "plot" => do_plot(c, &a),
        _ => do_calc(c, args),
    }
}

fn main() {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().map(String::as_str) == Some("--ish-manifest") {
        pr!("description: Calculator and maths toolbox: expressions, statistics, unit/base/time conversion, loans, primes, big numbers, matrices, equations, plots");
        pr!("version: {}", env!("CARGO_PKG_VERSION"));
        pr!("command: math");
        pr!("command: calc");
        return;
    }
    // Invoked by the shell as `BIN COMMAND ARGS...`; `calc ARGS` is `math calc ARGS`.
    let invoked = if argv.is_empty() {
        "math".to_string()
    } else {
        argv.remove(0)
    };
    if invoked == "calc" {
        argv.insert(0, "calc".into());
    }
    argv.retain(|a| !a.is_empty());
    let mut ctx = Ctx::new();
    let code = match run(&mut ctx, &argv) {
        Ok(()) => ctx.exit_code,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "math: {e}");
            1
        }
    };
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}
