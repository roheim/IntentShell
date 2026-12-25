//! Arithmetic for `$((...))` and `((...))`.
//!
//! Supports decimal, hex (`0x`) and octal (leading `0`) integers, variables
//! (`x` or `$x`, unset or non-numeric counts as 0), `++` and `--`, unary
//! `+ - ! ~`, binary `** * / % + - << >> < <= > >= == != & ^ | && ||`, the
//! items of lists (`a[i]`), the ternary `?:`, assignments (`=`, `+=`, ...), `,`
//! and parentheses. Whole numbers are 64-bit and wrapping; division by zero is an error. A
//! number with a decimal point, as `1.5`, makes the result decimal too.

use std::cmp::Ordering::{Equal, Greater, Less};

use crate::shell::Shell;

/// A whole or a decimal number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Num {
    Int(i64),
    Float(f64),
}

impl std::fmt::Display for Num {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Num::Int(n) => write!(f, "{n}"),
            // `3`, not `3.0`, so that whole results work with `test -eq`.
            Num::Float(n) => write!(f, "{n}"),
        }
    }
}

impl Num {
    pub fn truth(self) -> bool {
        match self {
            Num::Int(n) => n != 0,
            Num::Float(n) => n != 0.0,
        }
    }

    fn float(self) -> f64 {
        match self {
            Num::Int(n) => n as f64,
            Num::Float(n) => n,
        }
    }

    /// The number where only a whole one makes sense.
    pub fn int(self) -> Result<i64, String> {
        match self {
            Num::Int(n) => Ok(n),
            Num::Float(n) if n.fract() == 0.0 => Ok(n as i64),
            Num::Float(n) => Err(format!("'{n}' is not a whole number")),
        }
    }

    fn parse(text: &str) -> Option<Num> {
        let text = text.trim();
        if let Ok(n) = text.parse() {
            return Some(Num::Int(n));
        }
        // Not `inf`, `nan` or `1e5`.
        let digits = text.strip_prefix('-').unwrap_or(text);
        (digits.contains('.') && digits.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .then(|| text.parse().ok().map(Num::Float))
            .flatten()
    }
}

fn flag(value: bool) -> Num {
    Num::Int(i64::from(value))
}

fn order(l: Num, r: Num) -> Option<std::cmp::Ordering> {
    match (l, r) {
        (Num::Int(a), Num::Int(b)) => Some(a.cmp(&b)),
        _ => l.float().partial_cmp(&r.float()),
    }
}

pub fn eval(shell: &Shell, expr: &str) -> Result<Num, String> {
    eval_assigning(shell, expr).map(|(value, _)| value)
}

/// The value of `expr` and the variables it assigned, which the caller sets.
pub fn eval_assigning(shell: &Shell, expr: &str) -> Result<(Num, Vec<(String, Num)>), String> {
    let mut p = Parser {
        chars: expr.chars().collect(),
        pos: 0,
        shell,
        assigned: Vec::new(),
        skip: 0,
    };
    let v = p.comma()?;
    p.skip_ws();
    if p.pos < p.chars.len() {
        return Err(format!(
            "unexpected '{}' in '{}'",
            p.chars[p.pos],
            expr.trim()
        ));
    }
    Ok((v, p.assigned))
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    shell: &'a Shell,
    /// Assignments made so far, in order.
    assigned: Vec<(String, Num)>,
    /// Above 0 in a branch that is not taken: no effects, no division errors.
    skip: usize,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn comma(&mut self) -> Result<Num, String> {
        let mut v = self.assignment()?;
        while self.eat(",", &[]) {
            v = self.assignment()?;
        }
        Ok(v)
    }

    fn assignment(&mut self) -> Result<Num, String> {
        const OPS: &[&str] = &[
            "<<=", ">>=", "+=", "-=", "*=", "/=", "%=", "&=", "^=", "|=", "=",
        ];
        let start = self.pos;
        self.skip_ws();
        if let Some(name) = self.name() {
            self.skip_ws();
            let rest: String = self.chars[self.pos..].iter().take(3).collect();
            let op = OPS.iter().find(|op| rest.starts_with(**op));
            if let Some(op) = op.filter(|_| !rest.starts_with("==")) {
                self.pos += op.len();
                let right = self.assignment()?;
                let value = match &op[..op.len() - 1] {
                    "" => right,
                    binary => self.apply(binary, self.lookup(&name)?, right)?,
                };
                self.assign(&name, value);
                return Ok(value);
            }
        }
        self.pos = start;
        self.ternary()
    }

    /// A variable name without `$` at the current position.
    fn name(&mut self) -> Option<String> {
        let first = *self.chars.get(self.pos)?;
        if !(first == '_' || first.is_ascii_alphabetic()) {
            return None;
        }
        let start = self.pos;
        while self
            .chars
            .get(self.pos)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
        {
            self.pos += 1;
        }
        let name: String = self.chars[start..self.pos].iter().collect();
        if self.chars.get(self.pos) == Some(&'[') {
            if let Some(item) = self.item(&name) {
                return Some(item);
            }
        }
        Some(name)
    }

    /// The `[...]` after the name of a list, with the number or key in it
    /// worked out: `a[i + 1]` is `a[3]`.
    fn item(&mut self, list: &str) -> Option<String> {
        let start = self.pos;
        if self.shell.is_map(list) {
            let mut key = String::new();
            self.pos += 1;
            while let Some(c) = self.chars.get(self.pos).copied() {
                self.pos += 1;
                match c {
                    ']' => return Some(format!("{list}[{key}]")),
                    '$' => {
                        let name = self.name().unwrap_or_default();
                        key.push_str(&self.shell.get_var(&name).unwrap_or_default());
                    }
                    '"' | '\'' => {}
                    c => key.push(c),
                }
            }
        } else {
            self.pos += 1;
            let at = self.comma().ok().and_then(|n| n.int().ok());
            if let Some(at) = at.filter(|_| self.eat("]", &[])) {
                return Some(format!("{list}[{at}]"));
            }
        }
        self.pos = start;
        None
    }

    fn lookup(&self, name: &str) -> Result<Num, String> {
        if let Some((_, v)) = self.assigned.iter().rev().find(|(n, _)| n == name) {
            return Ok(*v);
        }
        match self.shell.get_var(name) {
            Some(v) => Ok(Num::parse(&v).unwrap_or(Num::Int(0))),
            None if self.shell.nounset && self.skip == 0 => {
                Err(format!("{name}: unbound variable"))
            }
            None => Ok(Num::Int(0)),
        }
    }

    fn assign(&mut self, name: &str, value: Num) {
        if self.skip == 0 {
            self.assigned.push((name.to_string(), value));
        }
    }

    fn apply(&self, op: &str, l: Num, r: Num) -> Result<Num, String> {
        if matches!(op, "/" | "%") && !r.truth() {
            return if self.skip > 0 {
                Ok(Num::Int(0))
            } else {
                Err("division by zero".into())
            };
        }
        if let (Num::Int(l), Num::Int(r)) = (l, r) {
            return Ok(Num::Int(match op {
                "+" => l.wrapping_add(r),
                "-" => l.wrapping_sub(r),
                "*" => l.wrapping_mul(r),
                "/" => l.wrapping_div(r),
                "%" => l.wrapping_rem(r),
                "<<" => l.wrapping_shl(r as u32),
                ">>" => l.wrapping_shr(r as u32),
                "&" => l & r,
                "^" => l ^ r,
                _ => l | r,
            }));
        }
        let (a, b) = (l.float(), r.float());
        Ok(Num::Float(match op {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            "/" => a / b,
            "%" => a % b,
            _ if self.skip > 0 => 0.0,
            _ => return Err(format!("'{op}' needs whole numbers")),
        }))
    }

    /// Parse with `branch`, without effects unless it is `taken`.
    fn when(
        &mut self,
        taken: bool,
        branch: fn(&mut Self) -> Result<Num, String>,
    ) -> Result<Num, String> {
        self.skip += usize::from(!taken);
        let v = branch(self);
        self.skip -= usize::from(!taken);
        v
    }

    /// Consume `op` if it is next (and not a prefix of a longer operator in `longer`).
    fn eat(&mut self, op: &str, longer: &[&str]) -> bool {
        self.skip_ws();
        let rest: String = self.chars[self.pos..].iter().take(2).collect();
        if rest.starts_with(op) && !longer.iter().any(|l| rest.starts_with(l)) {
            self.pos += op.chars().count();
            true
        } else {
            false
        }
    }

    fn ternary(&mut self) -> Result<Num, String> {
        let cond = self.logical_or()?;
        if self.eat("?", &[]) {
            let a = self.when(cond.truth(), Self::assignment)?;
            if !self.eat(":", &[]) {
                return Err("expected ':' in conditional".into());
            }
            let b = self.when(!cond.truth(), Self::ternary)?;
            return Ok(if cond.truth() { a } else { b });
        }
        Ok(cond)
    }

    fn logical_or(&mut self) -> Result<Num, String> {
        let mut l = self.logical_and()?;
        while self.eat("||", &[]) {
            let r = self.when(!l.truth(), Self::logical_and)?;
            l = flag(l.truth() || r.truth());
        }
        Ok(l)
    }

    fn logical_and(&mut self) -> Result<Num, String> {
        let mut l = self.bit_or()?;
        while self.eat("&&", &[]) {
            let r = self.when(l.truth(), Self::bit_or)?;
            l = flag(l.truth() && r.truth());
        }
        Ok(l)
    }

    fn bit_or(&mut self) -> Result<Num, String> {
        let mut l = self.bit_xor()?;
        while self.eat("|", &["||", "|="]) {
            let r = self.bit_xor()?;
            l = self.apply("|", l, r)?;
        }
        Ok(l)
    }

    fn bit_xor(&mut self) -> Result<Num, String> {
        let mut l = self.bit_and()?;
        while self.eat("^", &[]) {
            let r = self.bit_and()?;
            l = self.apply("^", l, r)?;
        }
        Ok(l)
    }

    fn bit_and(&mut self) -> Result<Num, String> {
        let mut l = self.equality()?;
        while self.eat("&", &["&&", "&="]) {
            let r = self.equality()?;
            l = self.apply("&", l, r)?;
        }
        Ok(l)
    }

    fn equality(&mut self) -> Result<Num, String> {
        let mut l = self.relational()?;
        loop {
            if self.eat("==", &[]) {
                l = flag(order(l, self.relational()?) == Some(Equal));
            } else if self.eat("!=", &[]) {
                l = flag(order(l, self.relational()?) != Some(Equal));
            } else {
                return Ok(l);
            }
        }
    }

    fn relational(&mut self) -> Result<Num, String> {
        let mut l = self.shift()?;
        loop {
            if self.eat("<=", &[]) {
                l = flag(matches!(order(l, self.shift()?), Some(Less | Equal)));
            } else if self.eat(">=", &[]) {
                l = flag(matches!(order(l, self.shift()?), Some(Greater | Equal)));
            } else if self.eat("<", &["<<"]) {
                l = flag(order(l, self.shift()?) == Some(Less));
            } else if self.eat(">", &[">>"]) {
                l = flag(order(l, self.shift()?) == Some(Greater));
            } else {
                return Ok(l);
            }
        }
    }

    fn shift(&mut self) -> Result<Num, String> {
        let mut l = self.additive()?;
        loop {
            if self.eat("<<", &[]) {
                let r = self.additive()?;
                l = self.apply("<<", l, r)?;
            } else if self.eat(">>", &[]) {
                let r = self.additive()?;
                l = self.apply(">>", l, r)?;
            } else {
                return Ok(l);
            }
        }
    }

    fn additive(&mut self) -> Result<Num, String> {
        let mut l = self.multiplicative()?;
        loop {
            if self.eat("+", &[]) {
                let r = self.multiplicative()?;
                l = self.apply("+", l, r)?;
            } else if self.eat("-", &[]) {
                let r = self.multiplicative()?;
                l = self.apply("-", l, r)?;
            } else {
                return Ok(l);
            }
        }
    }

    fn multiplicative(&mut self) -> Result<Num, String> {
        let mut l = self.power()?;
        loop {
            let op = if self.eat("*", &["**"]) {
                "*"
            } else if self.eat("/", &[]) {
                "/"
            } else if self.eat("%", &[]) {
                "%"
            } else {
                return Ok(l);
            };
            let r = self.power()?;
            l = self.apply(op, l, r)?;
        }
    }

    fn power(&mut self) -> Result<Num, String> {
        let base = self.unary()?;
        if !self.eat("**", &[]) {
            return Ok(base);
        }
        let exponent = self.power()?;
        let (Num::Int(base_int), Num::Int(mut exponent_int)) = (base, exponent) else {
            return Ok(Num::Float(base.float().powf(exponent.float())));
        };
        if exponent_int < 0 {
            if self.skip > 0 {
                return Ok(Num::Int(0));
            }
            return Err("negative exponent".into());
        }
        let (mut factor, mut out) = (base_int, 1i64);
        while exponent_int > 0 {
            if exponent_int & 1 == 1 {
                out = out.wrapping_mul(factor);
            }
            factor = factor.wrapping_mul(factor);
            exponent_int >>= 1;
        }
        Ok(Num::Int(out))
    }

    fn unary(&mut self) -> Result<Num, String> {
        // `++x` and `--x`; before anything but a name they are two signs.
        let start = self.pos;
        for (op, step) in [("++", 1), ("--", -1)] {
            if self.eat(op, &[]) {
                self.skip_ws();
                if let Some(name) = self.name() {
                    let old = self.lookup(&name)?;
                    let value = self.apply("+", old, Num::Int(step))?;
                    self.assign(&name, value);
                    return Ok(value);
                }
                self.pos = start;
            }
        }
        if self.eat("-", &[]) {
            return Ok(match self.unary()? {
                Num::Int(n) => Num::Int(n.wrapping_neg()),
                Num::Float(n) => Num::Float(-n),
            });
        }
        if self.eat("+", &[]) {
            return self.unary();
        }
        if self.eat("!", &["!="]) {
            return Ok(flag(!self.unary()?.truth()));
        }
        if self.eat("~", &[]) {
            let value = self.unary()?.int()?;
            return Ok(Num::Int(!value));
        }
        self.primary()
    }

    /// The digits after `BASE#`, up to base 64: `0-9`, `a-z`, `A-Z`, `@`, `_`.
    fn based(&mut self, base: &str) -> Result<Num, String> {
        // `16#$x` and `16#${x}`, which arrives in parentheses.
        let from = match self.chars.get(self.pos) {
            Some('$') => self.pos + 1,
            Some('(') => self.pos + 1,
            _ => self.pos,
        };
        let digits: String = self.chars[from..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '_'))
            .collect();
        let mut end = from + digits.chars().count();
        let digits = match self.chars.get(self.pos) {
            Some('$') => self.shell.get_var(&digits).unwrap_or_default(),
            Some('(') if self.chars.get(end) == Some(&')') => {
                end += 1;
                digits
            }
            _ => digits,
        };
        self.pos = end;
        let bad = || format!("invalid number '{base}#{digits}'");
        let radix: i64 = base.parse().map_err(|_| bad())?;
        if !(2..=64).contains(&radix) || digits.is_empty() {
            return Err(bad());
        }
        let mut value = 0i64;
        for c in digits.chars() {
            let digit = match c {
                '0'..='9' => c as i64 - '0' as i64,
                'a'..='z' => c as i64 - 'a' as i64 + 10,
                // Up to base 36 both cases are the same digits.
                'A'..='Z' if radix <= 36 => c as i64 - 'A' as i64 + 10,
                'A'..='Z' => c as i64 - 'A' as i64 + 36,
                '@' => 62,
                '_' => 63,
                _ => radix,
            };
            if digit >= radix {
                return Err(bad());
            }
            value = value.wrapping_mul(radix).wrapping_add(digit);
        }
        Ok(Num::Int(value))
    }

    fn primary(&mut self) -> Result<Num, String> {
        self.skip_ws();
        let c = match self.chars.get(self.pos) {
            Some(c) => *c,
            None => return Err("unexpected end of expression".into()),
        };
        if c == '(' {
            self.pos += 1;
            let v = self.comma()?;
            if !self.eat(")", &[]) {
                return Err("missing ')'".into());
            }
            return Ok(v);
        }
        if c.is_ascii_digit() {
            let start = self.pos;
            while self.pos < self.chars.len()
                && (self.chars[self.pos].is_ascii_alphanumeric() || self.chars[self.pos] == '.')
            {
                self.pos += 1;
            }
            let tok: String = self.chars[start..self.pos].iter().collect();
            if self.chars.get(self.pos) == Some(&'#') {
                self.pos += 1;
                return self.based(&tok);
            }
            if tok.contains('.') {
                return Num::parse(&tok).ok_or_else(|| format!("invalid number '{tok}'"));
            }
            let parsed = match tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
                Some(hex) => i64::from_str_radix(hex, 16),
                None if tok.len() > 1 && tok.starts_with('0') => i64::from_str_radix(&tok[1..], 8),
                None => tok.parse::<i64>(),
            };
            return parsed
                .map(Num::Int)
                .map_err(|_| format!("invalid number '{tok}'"));
        }
        if c == '$' || c == '_' || c.is_ascii_alphabetic() {
            let start = self.pos;
            if c == '$' {
                self.pos += 1;
            }
            let name_start = self.pos;
            if matches!(self.chars.get(self.pos), Some('?' | '!')) && c == '$' {
                self.pos += 1;
            } else {
                while self.pos < self.chars.len()
                    && (self.chars[self.pos].is_ascii_alphanumeric() || self.chars[self.pos] == '_')
                {
                    self.pos += 1;
                }
            }
            if self.pos == name_start {
                return Err(format!("unexpected '{}'", self.chars[start]));
            }
            let mut name: String = self.chars[name_start..self.pos].iter().collect();
            if c != '$' && self.chars.get(self.pos) == Some(&'[') {
                name = self
                    .item(&name)
                    .ok_or_else(|| format!("a bad index of '{name}'"))?;
            }
            let value = self.lookup(&name)?;
            // `x++` and `x--` give the value from before.
            if c != '$' {
                for (op, step) in [("++", 1), ("--", -1)] {
                    let after = self.pos;
                    if self.eat(op, &[]) {
                        // `a--1` is `a - -1`.
                        if self
                            .chars
                            .get(self.pos)
                            .is_some_and(char::is_ascii_alphanumeric)
                        {
                            self.pos = after;
                        } else {
                            let next = self.apply("+", value, Num::Int(step))?;
                            self.assign(&name, next);
                        }
                        break;
                    }
                }
            }
            return Ok(value);
        }
        Err(format!("unexpected '{c}'"))
    }
}
