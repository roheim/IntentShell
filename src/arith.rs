//! Integer arithmetic for `$((...))` expansion.
//!
//! Supports decimal, hex (`0x`) and octal (leading `0`) integers, variables
//! (`x` or `$x`, unset or non-numeric counts as 0), `++` and `--`, unary
//! `+ - ! ~`, binary `** * / % + - << >> < <= > >= == != & ^ | && ||`, the
//! ternary `?:`, assignments (`=`, `+=`, ...), `,` and parentheses.
//! Arithmetic is 64-bit and wrapping; division by zero is an error.

use crate::shell::Shell;

pub fn eval(shell: &Shell, expr: &str) -> Result<i64, String> {
    eval_assigning(shell, expr).map(|(value, _)| value)
}

/// The value of `expr` and the variables it assigned, which the caller sets.
pub fn eval_assigning(shell: &Shell, expr: &str) -> Result<(i64, Vec<(String, i64)>), String> {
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
    assigned: Vec<(String, i64)>,
    /// Above 0 in a branch that is not taken: no effects, no division errors.
    skip: usize,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn comma(&mut self) -> Result<i64, String> {
        let mut v = self.assignment()?;
        while self.eat(",", &[]) {
            v = self.assignment()?;
        }
        Ok(v)
    }

    fn assignment(&mut self) -> Result<i64, String> {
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
        Some(self.chars[start..self.pos].iter().collect())
    }

    fn lookup(&self, name: &str) -> Result<i64, String> {
        if let Some((_, v)) = self.assigned.iter().rev().find(|(n, _)| n == name) {
            return Ok(*v);
        }
        match self.shell.get_var(name) {
            Some(v) => Ok(v.trim().parse::<i64>().unwrap_or(0)),
            None if self.shell.nounset && self.skip == 0 => {
                Err(format!("{name}: unbound variable"))
            }
            None => Ok(0),
        }
    }

    fn assign(&mut self, name: &str, value: i64) {
        if self.skip == 0 {
            self.assigned.push((name.to_string(), value));
        }
    }

    fn apply(&self, op: &str, l: i64, r: i64) -> Result<i64, String> {
        Ok(match op {
            "+" => l.wrapping_add(r),
            "-" => l.wrapping_sub(r),
            "*" => l.wrapping_mul(r),
            "/" | "%" if r == 0 => {
                if self.skip > 0 {
                    0
                } else {
                    return Err("division by zero".into());
                }
            }
            "/" => l.wrapping_div(r),
            "%" => l.wrapping_rem(r),
            "<<" => l.wrapping_shl(r as u32),
            ">>" => l.wrapping_shr(r as u32),
            "&" => l & r,
            "^" => l ^ r,
            _ => l | r,
        })
    }

    /// Parse with `branch`, without effects unless it is `taken`.
    fn when(
        &mut self,
        taken: bool,
        branch: fn(&mut Self) -> Result<i64, String>,
    ) -> Result<i64, String> {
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

    fn ternary(&mut self) -> Result<i64, String> {
        let cond = self.logical_or()?;
        if self.eat("?", &[]) {
            let a = self.when(cond != 0, Self::assignment)?;
            if !self.eat(":", &[]) {
                return Err("expected ':' in conditional".into());
            }
            let b = self.when(cond == 0, Self::ternary)?;
            return Ok(if cond != 0 { a } else { b });
        }
        Ok(cond)
    }

    fn logical_or(&mut self) -> Result<i64, String> {
        let mut l = self.logical_and()?;
        while self.eat("||", &[]) {
            let r = self.when(l == 0, Self::logical_and)?;
            l = (l != 0 || r != 0) as i64;
        }
        Ok(l)
    }

    fn logical_and(&mut self) -> Result<i64, String> {
        let mut l = self.bit_or()?;
        while self.eat("&&", &[]) {
            let r = self.when(l != 0, Self::bit_or)?;
            l = (l != 0 && r != 0) as i64;
        }
        Ok(l)
    }

    fn bit_or(&mut self) -> Result<i64, String> {
        let mut l = self.bit_xor()?;
        while self.eat("|", &["||", "|="]) {
            l |= self.bit_xor()?;
        }
        Ok(l)
    }

    fn bit_xor(&mut self) -> Result<i64, String> {
        let mut l = self.bit_and()?;
        while self.eat("^", &[]) {
            l ^= self.bit_and()?;
        }
        Ok(l)
    }

    fn bit_and(&mut self) -> Result<i64, String> {
        let mut l = self.equality()?;
        while self.eat("&", &["&&", "&="]) {
            l &= self.equality()?;
        }
        Ok(l)
    }

    fn equality(&mut self) -> Result<i64, String> {
        let mut l = self.relational()?;
        loop {
            if self.eat("==", &[]) {
                l = (l == self.relational()?) as i64;
            } else if self.eat("!=", &[]) {
                l = (l != self.relational()?) as i64;
            } else {
                return Ok(l);
            }
        }
    }

    fn relational(&mut self) -> Result<i64, String> {
        let mut l = self.shift()?;
        loop {
            if self.eat("<=", &[]) {
                l = (l <= self.shift()?) as i64;
            } else if self.eat(">=", &[]) {
                l = (l >= self.shift()?) as i64;
            } else if self.eat("<", &["<<"]) {
                l = (l < self.shift()?) as i64;
            } else if self.eat(">", &[">>"]) {
                l = (l > self.shift()?) as i64;
            } else {
                return Ok(l);
            }
        }
    }

    fn shift(&mut self) -> Result<i64, String> {
        let mut l = self.additive()?;
        loop {
            if self.eat("<<", &[]) {
                let r = self.additive()?;
                l = l.wrapping_shl(r as u32);
            } else if self.eat(">>", &[]) {
                let r = self.additive()?;
                l = l.wrapping_shr(r as u32);
            } else {
                return Ok(l);
            }
        }
    }

    fn additive(&mut self) -> Result<i64, String> {
        let mut l = self.multiplicative()?;
        loop {
            if self.eat("+", &[]) {
                l = l.wrapping_add(self.multiplicative()?);
            } else if self.eat("-", &[]) {
                l = l.wrapping_sub(self.multiplicative()?);
            } else {
                return Ok(l);
            }
        }
    }

    fn multiplicative(&mut self) -> Result<i64, String> {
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

    fn power(&mut self) -> Result<i64, String> {
        let base = self.unary()?;
        if !self.eat("**", &[]) {
            return Ok(base);
        }
        let mut exponent = self.power()?;
        if exponent < 0 {
            if self.skip > 0 {
                return Ok(0);
            }
            return Err("negative exponent".into());
        }
        let (mut base, mut out) = (base, 1i64);
        while exponent > 0 {
            if exponent & 1 == 1 {
                out = out.wrapping_mul(base);
            }
            base = base.wrapping_mul(base);
            exponent >>= 1;
        }
        Ok(out)
    }

    fn unary(&mut self) -> Result<i64, String> {
        // `++x` and `--x`; before anything but a name they are two signs.
        let start = self.pos;
        for (op, step) in [("++", 1), ("--", -1)] {
            if self.eat(op, &[]) {
                self.skip_ws();
                if let Some(name) = self.name() {
                    let value = self.lookup(&name)?.wrapping_add(step);
                    self.assign(&name, value);
                    return Ok(value);
                }
                self.pos = start;
            }
        }
        if self.eat("-", &[]) {
            return Ok(self.unary()?.wrapping_neg());
        }
        if self.eat("+", &[]) {
            return self.unary();
        }
        if self.eat("!", &["!="]) {
            return Ok((self.unary()? == 0) as i64);
        }
        if self.eat("~", &[]) {
            return Ok(!self.unary()?);
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<i64, String> {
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
            while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_alphanumeric() {
                self.pos += 1;
            }
            let tok: String = self.chars[start..self.pos].iter().collect();
            let parsed = match tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
                Some(hex) => i64::from_str_radix(hex, 16),
                None if tok.len() > 1 && tok.starts_with('0') => i64::from_str_radix(&tok[1..], 8),
                None => tok.parse::<i64>(),
            };
            return parsed.map_err(|_| format!("invalid number '{tok}'"));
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
            let name: String = self.chars[name_start..self.pos].iter().collect();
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
                            self.assign(&name, value.wrapping_add(step));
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
