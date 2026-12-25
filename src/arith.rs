//! Integer arithmetic for `$((...))` expansion.
//!
//! Supports decimal/hex (`0x`) integers, variables (`x` or `$x`, unset or
//! non-numeric counts as 0), unary `+ - ! ~`, binary `* / % + - << >> < <= > >=
//! == != & ^ | && ||`, the ternary `?:`, and parentheses. Arithmetic is
//! 64-bit and wrapping; division by zero is an error.

use crate::shell::Shell;

pub fn eval(shell: &Shell, expr: &str) -> Result<i64, String> {
    let mut p = Parser {
        chars: expr.chars().collect(),
        pos: 0,
        shell,
    };
    let v = p.ternary()?;
    p.skip_ws();
    if p.pos < p.chars.len() {
        return Err(format!(
            "unexpected '{}' in '{}'",
            p.chars[p.pos],
            expr.trim()
        ));
    }
    Ok(v)
}

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    shell: &'a Shell,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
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
            let a = self.ternary()?;
            if !self.eat(":", &[]) {
                return Err("expected ':' in conditional".into());
            }
            let b = self.ternary()?;
            return Ok(if cond != 0 { a } else { b });
        }
        Ok(cond)
    }

    fn logical_or(&mut self) -> Result<i64, String> {
        let mut l = self.logical_and()?;
        while self.eat("||", &[]) {
            let r = self.logical_and()?;
            l = (l != 0 || r != 0) as i64;
        }
        Ok(l)
    }

    fn logical_and(&mut self) -> Result<i64, String> {
        let mut l = self.bit_or()?;
        while self.eat("&&", &[]) {
            let r = self.bit_or()?;
            l = (l != 0 && r != 0) as i64;
        }
        Ok(l)
    }

    fn bit_or(&mut self) -> Result<i64, String> {
        let mut l = self.bit_xor()?;
        while self.eat("|", &["||"]) {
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
        while self.eat("&", &["&&"]) {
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
        let mut l = self.unary()?;
        loop {
            if self.eat("*", &[]) {
                l = l.wrapping_mul(self.unary()?);
            } else if self.eat("/", &[]) {
                let r = self.unary()?;
                if r == 0 {
                    return Err("division by zero".into());
                }
                l = l.wrapping_div(r);
            } else if self.eat("%", &[]) {
                let r = self.unary()?;
                if r == 0 {
                    return Err("division by zero".into());
                }
                l = l.wrapping_rem(r);
            } else {
                return Ok(l);
            }
        }
    }

    fn unary(&mut self) -> Result<i64, String> {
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
            let v = self.ternary()?;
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
            let val = match self.shell.get_var(&name) {
                Some(v) => v,
                None if self.shell.nounset => return Err(format!("{name}: unbound variable")),
                None => String::new(),
            };
            return Ok(val.trim().parse::<i64>().unwrap_or(0));
        }
        Err(format!("unexpected '{c}'"))
    }
}
