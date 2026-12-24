use crate::ast::{
    Command, List, ListOp, Pipeline, Redirect, RedirectKind, Script, SimpleCommand, Statement,
    StmtKind, Word,
};
use crate::lexer::{tokenize, SpannedToken, Token};

#[derive(Debug, Clone)]
pub struct ParseError {
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "parse error: {}", self.message)
    }
}

pub fn parse_script(input: &str) -> Result<Script, ParseError> {
    let trimmed = input.trim_start();
    // Direct intent query: "? ..." or "?\t..."
    if let Some(rest) = trimmed.strip_prefix('?') {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return Ok(Script {
                statements: vec![Statement {
                    kind: StmtKind::Intent(rest.trim().to_string()),
                    background: false,
                }],
            });
        }
    }

    let tokens = tokenize(input).map_err(|e| ParseError {
        message: e.to_string(),
    })?;
    let mut parser = Parser {
        tokens,
        source: input,
        pos: 0,
        block_stops: Vec::new(),
    };
    let statements = parser.parse_statements(&[])?;
    Ok(Script { statements })
}

struct Parser<'a> {
    tokens: Vec<SpannedToken>,
    source: &'a str,
    pos: usize,
    block_stops: Vec<&'static str>,
}

impl<'a> Parser<'a> {
    fn is_active_stop(&self, word: &str) -> bool {
        self.block_stops.contains(&word)
    }
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos).map(|t| &t.token)
    }

    fn peek_word(&self) -> Option<String> {
        match self.peek() {
            Some(Token::Word(w)) if w.is_plain_literal() => w.as_literal(),
            _ => None,
        }
    }

    fn next_tok(&mut self) -> Option<SpannedToken> {
        if self.pos < self.tokens.len() {
            let t = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(t)
        } else {
            None
        }
    }

    fn skip_separators(&mut self) {
        while matches!(self.peek(), Some(Token::Newline | Token::Semi)) {
            self.pos += 1;
        }
    }

    fn parse_statements(
        &mut self,
        stop_keywords: &[&'static str],
    ) -> Result<Vec<Statement>, ParseError> {
        let saved_stops = self.block_stops.clone();
        self.block_stops = stop_keywords.to_vec();
        let mut stmts = Vec::new();
        loop {
            self.skip_separators();
            if self.pos >= self.tokens.len() {
                break;
            }
            if let Some(kw) = self.peek_word() {
                if stop_keywords.contains(&kw.as_str()) {
                    break;
                }
            }
            if matches!(self.peek(), Some(Token::RParen)) {
                break;
            }
            let stmt = self.parse_statement()?;
            stmts.push(stmt);
            // Require separator or stop keyword after statement
            match self.peek() {
                Some(Token::Newline | Token::Semi) => {
                    self.skip_separators();
                }
                Some(Token::Amp) => {
                    // Already consumed in parse_statement
                }
                None => break,
                Some(Token::Word(w)) if w.is_plain_literal() => {
                    if let Some(s) = w.as_literal() {
                        if stop_keywords.contains(&s.as_str()) {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        self.block_stops = saved_stops;
        Ok(stmts)
    }

    fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        let kind = if self.peek_word().as_deref() == Some("fn") {
            self.parse_fn()?
        } else {
            let mut list = self.parse_list()?;
            // A block on its own is a plain statement.
            let pipe = &mut list.first;
            let lone = list.rest.is_empty() && !pipe.negated && pipe.commands.len() == 1;
            match pipe.commands.pop() {
                Some(Command::Block {
                    kind, redirects, ..
                }) if lone && redirects.is_empty() => *kind,
                Some(last) => {
                    pipe.commands.push(last);
                    StmtKind::List(list)
                }
                None => StmtKind::List(list),
            }
        };
        let background = if matches!(self.peek(), Some(Token::Amp)) {
            self.pos += 1;
            true
        } else {
            false
        };
        Ok(Statement { kind, background })
    }

    fn parse_if(&mut self) -> Result<StmtKind, ParseError> {
        self.next_tok(); // consume 'if'
        let saved = self.block_stops.clone();
        self.block_stops = vec!["then", "elif", "else", "end", "fi"];
        let condition = Box::new(self.parse_list()?);
        self.block_stops = saved;
        self.skip_separators();
        if self.peek_word().as_deref() == Some("then") {
            self.next_tok();
        }
        let then_body = self.parse_statements(&["elif", "else", "end", "fi"])?;
        let mut elif_branches = Vec::new();
        while self.peek_word().as_deref() == Some("elif") {
            self.next_tok();
            let saved = self.block_stops.clone();
            self.block_stops = vec!["then", "elif", "else", "end", "fi"];
            let cond = self.parse_list()?;
            self.block_stops = saved;
            self.skip_separators();
            if self.peek_word().as_deref() == Some("then") {
                self.next_tok();
            }
            let body = self.parse_statements(&["elif", "else", "end", "fi"])?;
            elif_branches.push((cond, body));
        }
        let else_body = if self.peek_word().as_deref() == Some("else") {
            self.next_tok();
            Some(self.parse_statements(&["end", "fi"])?)
        } else {
            None
        };
        match self.peek_word().as_deref() {
            Some("end" | "fi") => {
                self.next_tok();
            }
            _ => {
                return Err(ParseError {
                    message: "expected 'end' (or 'fi') to close 'if'".to_string(),
                });
            }
        }
        Ok(StmtKind::If {
            condition,
            then_body,
            elif_branches,
            else_body,
        })
    }

    fn parse_for(&mut self) -> Result<StmtKind, ParseError> {
        self.next_tok(); // consume 'for'
        let var = match self.next_tok() {
            Some(SpannedToken {
                token: Token::Word(w),
                ..
            }) => w.as_literal().ok_or_else(|| ParseError {
                message: "expected variable name in 'for' loop".to_string(),
            })?,
            _ => {
                return Err(ParseError {
                    message: "expected variable name after 'for'".to_string(),
                });
            }
        };
        if self.peek_word().as_deref() != Some("in") {
            return Err(ParseError {
                message: "expected 'in' in 'for' loop".to_string(),
            });
        }
        self.next_tok(); // consume 'in'
        let mut items = Vec::new();
        while let Some(Token::Word(w)) = self.peek().cloned() {
            if w.is_plain_literal() && w.as_literal().as_deref() == Some("do") {
                break;
            }
            self.next_tok();
            items.push(w);
        }
        self.skip_separators();
        if self.peek_word().as_deref() == Some("do") {
            self.next_tok();
        }
        let body = self.parse_statements(&["end", "done"])?;
        match self.peek_word().as_deref() {
            Some("end" | "done") => {
                self.next_tok();
            }
            _ => {
                return Err(ParseError {
                    message: "expected 'end' (or 'done') to close 'for'".to_string(),
                });
            }
        }
        Ok(StmtKind::For { var, items, body })
    }

    fn parse_while(&mut self) -> Result<StmtKind, ParseError> {
        self.next_tok(); // consume 'while'
        let saved = self.block_stops.clone();
        self.block_stops = vec!["do", "end", "done"];
        let condition = Box::new(self.parse_list()?);
        self.block_stops = saved;
        self.skip_separators();
        if self.peek_word().as_deref() == Some("do") {
            self.next_tok();
        }
        let body = self.parse_statements(&["end", "done"])?;
        match self.peek_word().as_deref() {
            Some("end" | "done") => {
                self.next_tok();
            }
            _ => {
                return Err(ParseError {
                    message: "expected 'end' (or 'done') to close 'while'".to_string(),
                });
            }
        }
        Ok(StmtKind::While { condition, body })
    }

    fn parse_fn(&mut self) -> Result<StmtKind, ParseError> {
        self.next_tok(); // consume 'fn'
        let name = match self.next_tok() {
            Some(SpannedToken {
                token: Token::Word(w),
                ..
            }) => w.as_literal().ok_or_else(|| ParseError {
                message: "expected function name after 'fn'".to_string(),
            })?,
            _ => {
                return Err(ParseError {
                    message: "expected function name after 'fn'".to_string(),
                });
            }
        };
        let mut params = Vec::new();
        if matches!(self.peek(), Some(Token::LParen)) {
            self.next_tok();
            while !matches!(self.peek(), Some(Token::RParen) | None) {
                match self.next_tok() {
                    Some(SpannedToken {
                        token: Token::Word(w),
                        ..
                    }) => {
                        if let Some(p) = w.as_literal() {
                            for part in p.split(',').filter(|s| !s.is_empty()) {
                                params.push(part.to_string());
                            }
                        }
                    }
                    _ => break,
                }
            }
            if matches!(self.peek(), Some(Token::RParen)) {
                self.next_tok();
            }
        }
        self.skip_separators();
        let body = self.parse_statements(&["end"])?;
        match self.peek_word().as_deref() {
            Some("end") => {
                self.next_tok();
            }
            _ => {
                return Err(ParseError {
                    message: "expected 'end' to close 'fn'".to_string(),
                });
            }
        }
        Ok(StmtKind::FnDef { name, params, body })
    }

    fn parse_return(&mut self) -> Result<StmtKind, ParseError> {
        self.next_tok(); // consume 'return'
        let at_stop = self.peek_word().is_some_and(|w| self.is_active_stop(&w));
        let val = match self.peek().cloned() {
            Some(Token::Word(w)) if !at_stop => {
                self.next_tok();
                Some(w)
            }
            _ => None,
        };
        Ok(StmtKind::Return(val))
    }

    fn parse_list(&mut self) -> Result<List, ParseError> {
        let first = self.parse_pipeline()?;
        let mut rest = Vec::new();
        loop {
            let op = match self.peek() {
                Some(Token::AndAnd) => ListOp::And,
                Some(Token::OrOr) => ListOp::Or,
                _ => break,
            };
            self.next_tok();
            while matches!(self.peek(), Some(Token::Newline)) {
                self.next_tok();
            }
            let rhs = self.parse_pipeline()?;
            rest.push((op, rhs));
        }
        Ok(List { first, rest })
    }

    fn parse_pipeline(&mut self) -> Result<Pipeline, ParseError> {
        let negated = if self.peek_word().as_deref() == Some("!") {
            self.next_tok();
            true
        } else {
            false
        };
        let first = self.parse_command()?;
        let mut commands = vec![first];
        while matches!(self.peek(), Some(Token::Pipe)) {
            self.next_tok();
            while matches!(self.peek(), Some(Token::Newline)) {
                self.next_tok();
            }
            commands.push(self.parse_command()?);
        }
        Ok(Pipeline { negated, commands })
    }

    /// One pipeline stage: a block or a simple command.
    fn parse_command(&mut self) -> Result<Command, ParseError> {
        let start = self.tokens.get(self.pos).map(|t| t.start).unwrap_or(0);
        let kind = match self.peek_word().as_deref() {
            Some("if") => self.parse_if()?,
            Some("for") => self.parse_for()?,
            Some("while") => self.parse_while()?,
            Some("return") => self.parse_return()?,
            Some("break") => {
                self.next_tok();
                StmtKind::Break
            }
            Some("continue") => {
                self.next_tok();
                StmtKind::Continue
            }
            _ => return Ok(Command::Simple(self.parse_simple_command()?)),
        };
        let mut redirects = Vec::new();
        while let Some(r) = self.parse_redirect()? {
            redirects.push(r);
        }
        let end = self.tokens[self.pos - 1].end;
        Ok(Command::Block {
            kind: Box::new(kind),
            redirects,
            raw: self.source.get(start..end).unwrap_or("").to_string(),
        })
    }

    /// A redirection at the current position, if there is one.
    fn parse_redirect(&mut self) -> Result<Option<Redirect>, ParseError> {
        let kind = match self.peek() {
            Some(Token::TwoGtAmpOne) => RedirectKind::StderrToOut,
            Some(Token::GtAmpTwo) => RedirectKind::StdoutToErr,
            Some(Token::Gt) => RedirectKind::StdoutTrunc,
            Some(Token::GtGt) => RedirectKind::StdoutAppend,
            Some(Token::Lt) => RedirectKind::Stdin,
            Some(Token::TwoGt) => RedirectKind::StderrTrunc,
            Some(Token::TwoGtGt) => RedirectKind::StderrAppend,
            Some(Token::AmpGt) => RedirectKind::BothTrunc,
            Some(Token::AmpGtGt) => RedirectKind::BothAppend,
            _ => return Ok(None),
        };
        self.pos += 1;
        let target = match kind {
            RedirectKind::StderrToOut => Word::plain("&1"),
            RedirectKind::StdoutToErr => Word::plain("&2"),
            _ => match self.next_tok().map(|t| t.token) {
                Some(Token::Word(target)) => target,
                _ => {
                    return Err(ParseError {
                        message: "expected filename after redirection operator".to_string(),
                    });
                }
            },
        };
        Ok(Some(Redirect { kind, target }))
    }

    fn parse_simple_command(&mut self) -> Result<SimpleCommand, ParseError> {
        let mut assignments = Vec::new();
        let mut words = Vec::new();
        let mut redirects = Vec::new();
        let start_byte = self.tokens.get(self.pos).map(|t| t.start).unwrap_or(0);
        let mut end_byte = start_byte;

        while let Some(st) = self.tokens.get(self.pos).cloned() {
            match st.token {
                Token::Word(w) => {
                    // Stop at active block keyword terminators (e.g. then, else, end, do, done, fi)
                    if w.is_plain_literal() {
                        if let Some(s) = w.as_literal() {
                            if self.is_active_stop(&s) {
                                break;
                            }
                        }
                    }
                    // Check for variable assignment prefix NAME=value before command word
                    if words.is_empty() {
                        if let Some((k, v)) = try_split_assignment(&w) {
                            assignments.push((k, v));
                            end_byte = st.end;
                            self.pos += 1;
                            continue;
                        }
                    }
                    words.push(w);
                    end_byte = st.end;
                    self.pos += 1;
                }
                _ => match self.parse_redirect()? {
                    Some(r) => {
                        redirects.push(r);
                        end_byte = self.tokens[self.pos - 1].end;
                    }
                    None => break,
                },
            }
        }

        if assignments.is_empty() && words.is_empty() && redirects.is_empty() {
            return Err(ParseError {
                message: "expected command".to_string(),
            });
        }

        let raw = self
            .source
            .get(start_byte..end_byte)
            .unwrap_or("")
            .trim()
            .to_string();

        Ok(SimpleCommand {
            assignments,
            words,
            redirects,
            raw,
        })
    }
}

fn try_split_assignment(word: &Word) -> Option<(String, Word)> {
    use crate::ast::WordPart;
    let first = word.parts.first()?;
    if let WordPart::Literal(s) = first {
        let eq_pos = s.find('=')?;
        let name = &s[..eq_pos];
        if !is_valid_ident(name) {
            return None;
        }
        let mut new_parts = Vec::new();
        let after = &s[eq_pos + 1..];
        if !after.is_empty() {
            new_parts.push(WordPart::Literal(after.to_string()));
        }
        new_parts.extend(word.parts[1..].iter().cloned());
        return Some((name.to_string(), Word { parts: new_parts }));
    }
    None
}

pub fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
