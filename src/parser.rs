use crate::ast::{
    ArmEnd, Command, CondExpr, FdOp, List, ListOp, MatchArm, Pipeline, Redirect, RedirectKind,
    Script, SimpleCommand, Statement, StmtKind, Word, WordPart,
};
use crate::lexer::{tokenize_at, SpannedToken, Token};

#[derive(Debug, Clone)]
pub struct ParseError {
    pub message: String,
    /// Byte offset in the source of the token at fault. For a block that is
    /// never closed, that is the word that opens it.
    pub at: usize,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "parse error: {}", self.message)
    }
}

pub fn parse_script(input: &str) -> Result<Script, ParseError> {
    let (script, end) = parse_script_to(input)?;
    if end < input.len() {
        return Err(ParseError {
            message: "unexpected ')'".to_string(),
            at: end,
        });
    }
    Ok(script)
}

/// Like [`parse_script`], plus the byte offset where parsing stopped: a `)`
/// without a `(` ends the script early.
pub fn parse_script_to(input: &str) -> Result<(Script, usize), ParseError> {
    let trimmed = input.trim_start();
    // Direct intent query: "? ..." or "?\t..."
    if let Some(rest) = trimmed.strip_prefix('?') {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            let script = Script {
                statements: vec![Statement {
                    kind: StmtKind::Intent(rest.trim().to_string()),
                    background: false,
                    source: String::new(),
                    start: input.len() - trimmed.len(),
                }],
            };
            return Ok((script, input.len()));
        }
    }

    let tokens = tokenize_at(input).map_err(|(e, at)| ParseError {
        message: e.to_string(),
        at,
    })?;
    let mut parser = Parser {
        tokens,
        source: input,
        pos: 0,
        block_stops: Vec::new(),
        in_case: false,
        newlines: input.match_indices('\n').map(|(i, _)| i).collect(),
    };
    let statements = parser.parse_statements(&[])?;
    let end = parser.offset();
    Ok((Script { statements }, end))
}

struct Parser<'a> {
    tokens: Vec<SpannedToken>,
    source: &'a str,
    pos: usize,
    block_stops: Vec<&'static str>,
    /// In the arm of a `case`, which `;;` ends.
    in_case: bool,
    /// Where the lines of the source end.
    newlines: Vec<usize>,
}

impl<'a> Parser<'a> {
    fn is_active_stop(&self, word: &str) -> bool {
        self.block_stops.contains(&word)
    }

    /// Byte offset of the current token, or of the end of the source.
    fn offset(&self) -> usize {
        self.tokens
            .get(self.pos)
            .map_or(self.source.len(), |t| t.start)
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
        while matches!(self.peek(), Some(Token::Newline | Token::Semi))
            && !(self.in_case && self.arm_end().is_some())
        {
            self.pos += 1;
        }
    }

    /// The `;;`, `;&` or `;;&` at the parser, and how many tokens it is.
    fn arm_end(&self) -> Option<(ArmEnd, usize)> {
        let is = |i: usize, token: Token| {
            let at = self.pos + i;
            self.tokens.get(at).is_some_and(|t| t.token == token)
                && (i == 0 || self.tokens[at - 1].end == self.tokens[at].start)
        };
        if !is(0, Token::Semi) {
            None
        } else if is(1, Token::Amp) {
            Some((ArmEnd::FallThrough, 2))
        } else if !is(1, Token::Semi) {
            None
        } else if is(2, Token::Amp) {
            Some((ArmEnd::TestNext, 3))
        } else {
            Some((ArmEnd::Done, 2))
        }
    }

    fn parse_statements(
        &mut self,
        stop_keywords: &[&'static str],
    ) -> Result<Vec<Statement>, ParseError> {
        self.parse_body(stop_keywords, false)
    }

    /// Statements up to a stop keyword or, with `arms`, up to a line that
    /// starts the next arm of the enclosing `match`.
    fn parse_body(
        &mut self,
        stop_keywords: &[&'static str],
        arms: bool,
    ) -> Result<Vec<Statement>, ParseError> {
        let saved_stops = self.block_stops.clone();
        self.block_stops = stop_keywords.to_vec();
        // A block inside an arm of `case` has its own separators.
        let in_case = std::mem::replace(&mut self.in_case, stop_keywords == ["esac"]);
        let mut stmts = Vec::new();
        loop {
            self.skip_separators();
            if self.pos >= self.tokens.len() || (self.in_case && self.arm_end().is_some()) {
                break;
            }
            if let Some(kw) = self.peek_word() {
                if stop_keywords.contains(&kw.as_str()) {
                    break;
                }
            }
            if matches!(self.peek(), Some(Token::RParen)) || (arms && self.at_match_arm()) {
                break;
            }
            let stmt = self.parse_statement()?;
            // `&` separates too.
            let separated = stmt.background;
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
                Some(Token::LParen) if !separated => {
                    return Err(ParseError {
                        message: "unexpected '('".to_string(),
                        at: self.offset(),
                    });
                }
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
        self.in_case = in_case;
        Ok(stmts)
    }

    fn parse_statement(&mut self) -> Result<Statement, ParseError> {
        let start = self.offset();
        let kind = if self.peek_word().as_deref() == Some("fn") {
            self.parse_fn()?
        } else if self.at_function_word() {
            self.next_tok();
            self.parse_sh_function()?
        } else if self.at_sh_function() {
            self.parse_sh_function()?
        } else {
            let mut list = self.parse_list()?;
            // A block on its own is a plain statement.
            let pipe = &mut list.first;
            let lone = list.rest.is_empty() && !pipe.negated && pipe.commands.len() == 1;
            match pipe.commands.pop() {
                // A subshell stays a list, so that its failure is noticed.
                Some(Command::Block {
                    kind, redirects, ..
                }) if lone
                    && redirects.is_empty()
                    && !matches!(
                        *kind,
                        StmtKind::Subshell(_) | StmtKind::Cond(_) | StmtKind::Arith(_)
                    ) =>
                {
                    *kind
                }
                Some(last) => {
                    pipe.commands.push(last);
                    StmtKind::List(list)
                }
                None => StmtKind::List(list),
            }
        };
        let source = self.since(start);
        let background = if matches!(self.peek(), Some(Token::Amp)) {
            self.pos += 1;
            true
        } else {
            false
        };
        Ok(Statement {
            kind,
            background,
            source: if background { source } else { String::new() },
            start,
        })
    }

    fn parse_subshell(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        let error = |message: &str| {
            Err(ParseError {
                message: message.to_string(),
                at: opener,
            })
        };
        self.next_tok(); // consume '('
        let body = self.parse_statements(&[])?;
        if !matches!(self.peek(), Some(Token::RParen)) {
            return error("expected ')' to close '('");
        }
        self.next_tok();
        if body.is_empty() {
            return error("expected command");
        }
        Ok(StmtKind::Subshell(body))
    }

    fn parse_group(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        self.next_tok(); // consume '{'
        let body = self.parse_statements(&["}"])?;
        if self.peek_word().as_deref() != Some("}") {
            return Err(ParseError {
                message: "expected '}' to close '{'".to_string(),
                at: opener,
            });
        }
        self.next_tok();
        Ok(StmtKind::Group(body))
    }

    fn parse_if(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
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
                    at: opener,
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

    /// The rest of `for ((init; condition; step)) ... end`.
    fn parse_for_arithmetic(&mut self, opener: usize) -> Result<StmtKind, ParseError> {
        let error = |message: &str| {
            Err(ParseError {
                message: message.to_string(),
                at: opener,
            })
        };
        let Some(Token::Arith(head)) = self.next_tok().map(|t| t.token) else {
            return error("expected '((' after 'for'");
        };
        let mut parts = head.split(';');
        let (Some(init), Some(condition), Some(step), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return error("expected 'for ((init; condition; step))'");
        };
        self.skip_separators();
        if self.peek_word().as_deref() == Some("do") {
            self.next_tok();
        }
        let body = match self.parse_braced_loop()? {
            Some(body) => body,
            None => {
                let body = self.parse_statements(&["end", "done"])?;
                if !matches!(self.peek_word().as_deref(), Some("end" | "done")) {
                    return error("expected 'end' (or 'done') to close 'for'");
                }
                self.next_tok();
                body
            }
        };
        Ok(StmtKind::ForArith {
            init: init.to_string(),
            condition: condition.to_string(),
            step: step.to_string(),
            body,
        })
    }

    /// The body of `for x in a b; { ...; }`. After a `do` or on a line of its own
    /// the `{` starts an ordinary block inside the loop.
    fn parse_braced_loop(&mut self) -> Result<Option<Vec<Statement>>, ParseError> {
        let inside = match self.pos.checked_sub(1).map(|i| &self.tokens[i].token) {
            Some(Token::Word(w)) => w.as_literal().as_deref() == Some("do"),
            Some(before) => *before == Token::Newline,
            None => false,
        };
        if inside || self.peek_word().as_deref() != Some("{") {
            return Ok(None);
        }
        match self.parse_group()? {
            StmtKind::Group(body) => Ok(Some(body)),
            _ => unreachable!("parse_group returns a group"),
        }
    }

    /// Is `select` the loop here, and not a program of that name?
    fn at_select(&self) -> bool {
        let next = |i: usize| self.tokens.get(self.pos + i).map(|t| &t.token);
        select_starts(next(1), next(2))
    }

    fn parse_for(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        let menu = self.peek_word().as_deref() == Some("select");
        let word = if menu { "select" } else { "for" };
        self.next_tok(); // consume 'for' or 'select'
        if matches!(self.peek(), Some(Token::Arith(_))) {
            return self.parse_for_arithmetic(opener);
        }
        let var = match self.next_tok() {
            Some(SpannedToken {
                token: Token::Word(w),
                ..
            }) => w.as_literal().ok_or_else(|| ParseError {
                message: "expected variable name in 'for' loop".to_string(),
                at: self.offset(),
            })?,
            _ => {
                return Err(ParseError {
                    message: "expected variable name after 'for'".to_string(),
                    at: self.offset(),
                });
            }
        };
        let mut items = Vec::new();
        if self.peek_word().as_deref() == Some("in") {
            self.next_tok(); // consume 'in'
            while let Some(Token::Word(w)) = self.peek().cloned() {
                if w.is_plain_literal() && w.as_literal().as_deref() == Some("do") {
                    break;
                }
                self.next_tok();
                items.push(w);
            }
        } else if matches!(self.peek(), Some(Token::Newline | Token::Semi))
            || self.peek_word().as_deref() == Some("do")
        {
            // Without `in` it goes through the arguments.
            items.push(Word {
                parts: vec![WordPart::DoubleQuoted(vec![WordPart::Var("@".to_string())])],
            });
        } else {
            return Err(ParseError {
                message: format!("expected 'in' in '{word}' loop"),
                at: self.offset(),
            });
        }
        self.skip_separators();
        if self.peek_word().as_deref() == Some("do") {
            self.next_tok();
        }
        let body = match self.parse_braced_loop()? {
            Some(body) => body,
            None => {
                let body = self.parse_statements(&["end", "done"])?;
                if !matches!(self.peek_word().as_deref(), Some("end" | "done")) {
                    return Err(ParseError {
                        message: format!("expected 'end' (or 'done') to close '{word}'"),
                        at: opener,
                    });
                }
                self.next_tok();
                body
            }
        };
        Ok(StmtKind::For {
            var,
            items,
            menu,
            body,
        })
    }

    fn parse_while(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        let until = self.peek_word().as_deref() == Some("until");
        self.next_tok(); // consume 'while' or 'until'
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
                    message: format!(
                        "expected 'end' (or 'done') to close '{}'",
                        if until { "until" } else { "while" }
                    ),
                    at: opener,
                });
            }
        }
        Ok(StmtKind::While {
            until,
            condition,
            body,
        })
    }

    fn parse_fn(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        self.next_tok(); // consume 'fn'
        let name = match self.next_tok() {
            Some(SpannedToken {
                token: Token::Word(w),
                ..
            }) => w.as_literal().ok_or_else(|| ParseError {
                message: "expected function name after 'fn'".to_string(),
                at: self.offset(),
            })?,
            _ => {
                return Err(ParseError {
                    message: "expected function name after 'fn'".to_string(),
                    at: self.offset(),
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
                    at: opener,
                });
            }
        }
        let source = self.since(opener);
        Ok(StmtKind::FnDef {
            name,
            params,
            body,
            source,
        })
    }

    /// The source from the byte offset `start` to the last token read.
    fn since(&self, start: usize) -> String {
        let end = self.tokens[self.pos - 1].end;
        self.source.get(start..end).unwrap_or("").to_string()
    }

    /// Is the parser at `name ()`?
    fn at_sh_function(&self) -> bool {
        let is_name = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.:".contains(c))
        };
        let tokens = self.tokens.get(self.pos..self.pos + 3);
        matches!(tokens, Some([_, open, close])
            if open.token == Token::LParen && close.token == Token::RParen)
            && self.peek_word().is_some_and(|w| is_name(&w))
    }

    /// Is the parser at `function name`, and not at a program of that name?
    fn at_function_word(&self) -> bool {
        let next = self.tokens.get(self.pos + 1).map(|t| &t.token);
        self.peek_word().as_deref() == Some("function")
            && matches!(next, Some(Token::Word(w)) if w.is_plain_literal())
    }

    /// `name() { ...; }` or `name() ( ... )`. After `function` the `()` can be
    /// left out.
    fn parse_sh_function(&mut self) -> Result<StmtKind, ParseError> {
        let start = match self.pos.checked_sub(1).map(|i| &self.tokens[i]) {
            Some(t) if !self.at_sh_function() => t.start,
            _ => self.offset(),
        };
        let name = self.peek_word().unwrap_or_default();
        self.pos += if self.at_sh_function() { 3 } else { 1 };
        while matches!(self.peek(), Some(Token::Newline)) {
            self.pos += 1;
        }
        let error = |message: &str, at| {
            Err(ParseError {
                message: message.to_string(),
                at,
            })
        };
        let body = if self.peek_word().as_deref() == Some("{") {
            match self.parse_group()? {
                StmtKind::Group(body) => body,
                _ => unreachable!("parse_group returns a group"),
            }
        } else if matches!(self.peek(), Some(Token::LParen)) {
            let at = self.offset();
            let kind = self.parse_subshell()?;
            vec![Statement {
                kind,
                background: false,
                source: String::new(),
                start: at,
            }]
        } else {
            return error("expected '{' after the name of the function", start);
        };
        // Redirections after the body are done at each call.
        let from = self.offset();
        let mut redirects = Vec::new();
        while let Some(r) = self.parse_redirect()? {
            redirects.push(r);
        }
        let body = if redirects.is_empty() {
            body
        } else {
            let raw = self.source.get(start..from).unwrap_or("").to_string();
            let block = Command::Block {
                kind: Box::new(StmtKind::Group(body)),
                redirects,
                start,
                raw,
            };
            vec![Statement {
                kind: StmtKind::List(List {
                    first: Pipeline {
                        negated: false,
                        timed: false,
                        commands: vec![block],
                    },
                    rest: Vec::new(),
                }),
                background: false,
                source: String::new(),
                start,
            }]
        };
        let source = self.since(start);
        Ok(StmtKind::FnDef {
            name,
            params: Vec::new(),
            body,
            source,
        })
    }

    /// `case WORD in PATTERN|PATTERN) ... ;; esac`, which runs as `match`.
    fn parse_case(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        let error = |message: &str, at| {
            Err(ParseError {
                message: message.to_string(),
                at,
            })
        };
        self.next_tok(); // consume 'case'
        let subject = match self.next_tok().map(|t| t.token) {
            Some(Token::Word(w)) => w,
            _ => return error("expected a word after 'case'", opener),
        };
        while matches!(self.peek(), Some(Token::Newline)) {
            self.pos += 1;
        }
        if self.peek_word().as_deref() != Some("in") {
            return error("expected 'in' after 'case WORD'", self.offset());
        }
        self.pos += 1;
        let mut arms = Vec::new();
        loop {
            self.skip_separators();
            match self.peek_word().as_deref() {
                Some("esac") => break,
                None if self.peek().is_none() => {
                    return error("expected 'esac' to close 'case'", opener)
                }
                _ => {}
            }
            if matches!(self.peek(), Some(Token::LParen)) {
                self.pos += 1;
            }
            let mut patterns = Vec::new();
            loop {
                match self.next_tok().map(|t| t.token) {
                    Some(Token::Word(w)) => patterns.push(w),
                    _ => return error("expected a pattern in 'case'", self.offset()),
                }
                match self.next_tok().map(|t| t.token) {
                    Some(Token::Pipe) => {}
                    Some(Token::RParen) => break,
                    _ => return error("expected ')' after the pattern in 'case'", self.offset()),
                }
            }
            let body = self.parse_statements(&["esac"])?;
            let end = self.arm_end();
            arms.push(MatchArm {
                patterns,
                body,
                then: end.map_or(ArmEnd::Done, |(then, _)| then),
            });
            if let Some((_, tokens)) = end {
                self.pos += tokens;
            } else if self.peek().is_none() {
                return error("expected 'esac' to close 'case'", opener);
            } else if self.peek_word().as_deref() != Some("esac") {
                return error("expected ';;' or 'esac' in 'case'", self.offset());
            }
        }
        self.pos += 1; // consume 'esac'
        Ok(StmtKind::Match {
            subject,
            arms,
            else_body: None,
        })
    }

    /// `[[ EXPRESSION ]]`.
    fn parse_cond(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        self.next_tok(); // consume '[['
        let expr = self.cond_or()?;
        self.skip_newlines();
        if self.peek_word().as_deref() != Some("]]") {
            return Err(ParseError {
                message: "expected ']]' to close '[['".to_string(),
                at: opener,
            });
        }
        self.pos += 1;
        Ok(StmtKind::Cond(Box::new(expr)))
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Some(Token::Newline)) {
            self.pos += 1;
        }
    }

    fn cond_or(&mut self) -> Result<CondExpr, ParseError> {
        let mut expr = self.cond_and()?;
        loop {
            self.skip_newlines();
            if !matches!(self.peek(), Some(Token::OrOr)) {
                return Ok(expr);
            }
            self.pos += 1;
            expr = CondExpr::Or(Box::new(expr), Box::new(self.cond_and()?));
        }
    }

    fn cond_and(&mut self) -> Result<CondExpr, ParseError> {
        let mut expr = self.cond_term()?;
        loop {
            self.skip_newlines();
            if !matches!(self.peek(), Some(Token::AndAnd)) {
                return Ok(expr);
            }
            self.pos += 1;
            expr = CondExpr::And(Box::new(expr), Box::new(self.cond_term()?));
        }
    }

    fn cond_term(&mut self) -> Result<CondExpr, ParseError> {
        self.skip_newlines();
        if self.peek_word().as_deref() == Some("!") {
            self.pos += 1;
            return Ok(CondExpr::Not(Box::new(self.cond_term()?)));
        }
        if matches!(self.peek(), Some(Token::LParen)) {
            self.pos += 1;
            let expr = self.cond_or()?;
            self.skip_newlines();
            if !matches!(self.peek(), Some(Token::RParen)) {
                return self.cond_error("expected ')' in '[['");
            }
            self.pos += 1;
            return Ok(expr);
        }
        let first = self.cond_word()?;
        let op = match self.peek() {
            Some(Token::Lt) => Some("<".to_string()),
            Some(Token::Gt) => Some(">".to_string()),
            _ => self.peek_word().filter(|w| {
                w == "==" || w == "=~" || crate::test_expr::BINARY.contains(&w.as_str())
            }),
        };
        if let Some(op) = op {
            self.pos += 1;
            let second = self.cond_word()?;
            return Ok(CondExpr::Binary(first, op, second));
        }
        let unary = first
            .is_plain_literal()
            .then(|| first.as_literal())
            .flatten()
            .filter(|s| s.len() == 2 && s.starts_with('-'));
        match unary {
            Some(op) if matches!(self.peek(), Some(Token::Word(_))) && !self.at_cond_end() => {
                Ok(CondExpr::Unary(op, self.cond_word()?))
            }
            _ => Ok(CondExpr::Word(first)),
        }
    }

    fn at_cond_end(&self) -> bool {
        self.peek_word().as_deref() == Some("]]")
    }

    fn cond_word(&mut self) -> Result<Word, ParseError> {
        match self.peek() {
            Some(Token::Word(w)) if !self.at_cond_end() => {
                let w = w.clone();
                self.pos += 1;
                Ok(w)
            }
            _ => self.cond_error("expected a word in '[['"),
        }
    }

    fn cond_error<T>(&self, message: &str) -> Result<T, ParseError> {
        Err(ParseError {
            message: message.to_string(),
            at: self.offset(),
        })
    }

    fn parse_match(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        self.next_tok(); // consume 'match'
        let subject = match self.next_tok() {
            Some(SpannedToken {
                token: Token::Word(w),
                ..
            }) => w,
            _ => {
                return Err(ParseError {
                    message: "expected a word after 'match'".to_string(),
                    at: self.offset(),
                });
            }
        };
        let mut arms = Vec::new();
        let mut else_body = None;
        loop {
            self.skip_separators();
            if self.at_match_arm() {
                let mut words = Vec::new();
                while self.peek_word().as_deref() != Some("then") {
                    if let Some(Token::Word(w)) = self.next_tok().map(|t| t.token) {
                        words.push(w);
                    }
                }
                self.next_tok(); // consume 'then'
                let body = self.parse_body(&["else", "end"], true)?;
                arms.push(MatchArm {
                    patterns: split_patterns(&words),
                    body,
                    then: ArmEnd::Done,
                });
                continue;
            }
            match self.peek_word().as_deref() {
                Some("else") => {
                    self.next_tok();
                    else_body = Some(self.parse_statements(&["end"])?);
                    if self.peek_word().as_deref() != Some("end") {
                        break;
                    }
                }
                Some("end") => {
                    self.next_tok();
                    return Ok(StmtKind::Match {
                        subject,
                        arms,
                        else_body,
                    });
                }
                Some(w) => {
                    return Err(ParseError {
                        message: format!("expected 'PATTERN then' in 'match', found '{w}'"),
                        at: self.offset(),
                    });
                }
                None => break,
            }
        }
        Err(ParseError {
            message: "expected 'end' to close 'match'".to_string(),
            at: opener,
        })
    }

    /// Is the parser at `PATTERN, PATTERN then`? Patterns are separated by
    /// commas, which tells an arm from a command such as `if x then`.
    fn at_match_arm(&self) -> bool {
        let ends_with_comma =
            |w: &Word| matches!(w.parts.last(), Some(WordPart::Literal(s)) if s.ends_with(','));
        let starts_with_comma =
            |w: &Word| matches!(w.parts.first(), Some(WordPart::Literal(s)) if s.starts_with(','));
        let mut prev: Option<&Word> = None;
        for t in &self.tokens[self.pos.min(self.tokens.len())..] {
            let Token::Word(w) = &t.token else {
                return false;
            };
            if w.is_plain_literal() && w.as_literal().as_deref() == Some("then") {
                return prev.is_some();
            }
            if prev.is_some_and(|p| !ends_with_comma(p) && !starts_with_comma(w)) {
                return false;
            }
            prev = Some(w);
        }
        false
    }

    fn parse_try(&mut self) -> Result<StmtKind, ParseError> {
        let opener = self.offset();
        self.next_tok(); // consume 'try'
        let body = self.parse_statements(&["catch", "end"])?;
        let catch_body = if self.peek_word().as_deref() == Some("catch") {
            self.next_tok();
            Some(self.parse_statements(&["end"])?)
        } else {
            None
        };
        if self.peek_word().as_deref() != Some("end") {
            return Err(ParseError {
                message: "expected 'end' to close 'try'".to_string(),
                at: opener,
            });
        }
        self.next_tok();
        Ok(StmtKind::Try { body, catch_body })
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
        // `time -v cmd` is the program of that name.
        let timed = self.peek_word().as_deref() == Some("time")
            && matches!(
                self.tokens.get(self.pos + 1).map(|t| &t.token),
                Some(Token::Word(w)) if !w.as_literal().is_some_and(|s| s.starts_with('-'))
            )
            || self.peek_word().as_deref() == Some("time")
                && matches!(
                    self.tokens.get(self.pos + 1).map(|t| &t.token),
                    Some(Token::LParen)
                );
        if timed {
            self.next_tok();
        }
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
        Ok(Pipeline {
            negated,
            timed,
            commands,
        })
    }

    /// One pipeline stage: a block or a simple command.
    fn parse_command(&mut self) -> Result<Command, ParseError> {
        let start = self.tokens.get(self.pos).map(|t| t.start).unwrap_or(0);
        let kind = match self.peek_word().as_deref() {
            _ if matches!(self.peek(), Some(Token::LParen)) => self.parse_subshell()?,
            _ if matches!(self.peek(), Some(Token::Arith(_))) => {
                match self.next_tok().map(|t| t.token) {
                    Some(Token::Arith(text)) => StmtKind::Arith(text),
                    _ => unreachable!("the token was just seen"),
                }
            }
            Some("{") => self.parse_group()?,
            Some("if") => self.parse_if()?,
            Some("for") => self.parse_for()?,
            Some("select") if self.at_select() => self.parse_for()?,
            Some("while" | "until") => self.parse_while()?,
            Some("match") => self.parse_match()?,
            Some("case") => self.parse_case()?,
            Some("[[") => self.parse_cond()?,
            Some("coproc") => self.parse_coproc()?,
            Some("try") => self.parse_try()?,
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
            start,
            raw: self.source.get(start..end).unwrap_or("").to_string(),
        })
    }

    /// `coproc command`, or `coproc NAME block`.
    fn parse_coproc(&mut self) -> Result<StmtKind, ParseError> {
        self.next_tok();
        let start = self.offset();
        let starts_block = match self.tokens.get(self.pos + 1).map(|t| &t.token) {
            Some(Token::LParen | Token::Arith(_)) => true,
            Some(Token::Word(w)) if w.is_plain_literal() => matches!(
                w.as_literal().as_deref(),
                Some(
                    "{" | "if"
                        | "for"
                        | "select"
                        | "while"
                        | "until"
                        | "case"
                        | "match"
                        | "try"
                        | "[["
                )
            ),
            _ => false,
        };
        let name = self.peek_word().filter(|w| {
            starts_block && is_valid_ident(w) && !matches!(w.as_str(), "if" | "while" | "until")
        });
        let start = match &name {
            Some(_) => {
                self.next_tok();
                self.offset()
            }
            None => start,
        };
        let command = self.parse_command()?;
        let end = self.tokens[self.pos - 1].end;
        Ok(StmtKind::Coproc {
            name: name.unwrap_or_else(|| "COPROC".to_string()),
            body: vec![Statement {
                kind: StmtKind::List(List {
                    first: Pipeline {
                        negated: false,
                        timed: false,
                        commands: vec![command],
                    },
                    rest: Vec::new(),
                }),
                background: false,
                source: self.source.get(start..end).unwrap_or("").to_string(),
                start,
            }],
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
            Some(Token::HereString) => RedirectKind::HereString,
            Some(Token::Fd(fd, FdOp::Here)) => {
                let fd = *fd;
                let at = self.offset();
                self.pos += 1;
                let Some(mut inner) = self.parse_redirect()? else {
                    return Err(ParseError {
                        message: "expected a word after '<<'".to_string(),
                        at,
                    });
                };
                if inner.kind == RedirectKind::HereString {
                    inner.target.parts.push(WordPart::SingleQuoted("\n".into()));
                }
                inner.kind = RedirectKind::Fd(fd, FdOp::Here);
                return Ok(Some(inner));
            }
            Some(Token::FdName(name)) => {
                let name = name.clone();
                self.pos += 1;
                let at = self.offset();
                let Some(mut inner) = self.parse_redirect()? else {
                    return Err(ParseError {
                        message: "expected a redirection".to_string(),
                        at,
                    });
                };
                if inner.kind == RedirectKind::HereString {
                    inner.target.parts.push(WordPart::SingleQuoted("\n".into()));
                }
                let op = match inner.kind {
                    RedirectKind::Stdin => FdOp::Read,
                    RedirectKind::StdoutTrunc => FdOp::Write,
                    RedirectKind::StdoutAppend => FdOp::Append,
                    RedirectKind::StdoutToErr => FdOp::Dup,
                    RedirectKind::HereDoc | RedirectKind::HereString => FdOp::Here,
                    RedirectKind::Fd(_, op) => op,
                    _ => {
                        return Err(ParseError {
                            message: "a descriptor number goes after >&".to_string(),
                            at,
                        })
                    }
                };
                inner.kind = RedirectKind::Fd(10, op);
                inner.var = Some(name);
                return Ok(Some(inner));
            }
            Some(Token::Fd(fd, op)) => RedirectKind::Fd(*fd, *op),
            Some(Token::HereDoc(body)) => {
                let target = body.clone();
                self.pos += 1;
                return Ok(Some(Redirect {
                    kind: RedirectKind::HereDoc,
                    target,
                    var: None,
                }));
            }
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
                        at: self.offset(),
                    });
                }
            },
        };
        Ok(Some(Redirect {
            kind,
            target,
            var: None,
        }))
    }

    /// In `where COLUMN > VALUE [and COLUMN < VALUE]...` the angle brackets
    /// after a column compare; anywhere else they redirect.
    fn parse_where_operator(&mut self, words: &[Word]) -> Option<Word> {
        let is_where = words
            .first()
            .is_some_and(|w| w.is_plain_literal() && w.as_literal().as_deref() == Some("where"));
        if !is_where || words.len() % 4 != 2 {
            return None;
        }
        let mut op = match self.peek() {
            Some(Token::Gt) => ">".to_string(),
            Some(Token::Lt) => "<".to_string(),
            _ => return None,
        };
        let end = self.tokens[self.pos].end;
        self.pos += 1;
        // `>=` arrives as `>` and a word that starts with `=`.
        if let Some(next) = self.tokens.get_mut(self.pos) {
            if let Token::Word(w) = &mut next.token {
                if let Some(WordPart::Literal(s)) = w.parts.first_mut() {
                    if next.start == end && s.starts_with('=') {
                        op.push('=');
                        s.remove(0);
                        if s.is_empty() {
                            w.parts.remove(0);
                        }
                        if w.parts.is_empty() {
                            self.pos += 1;
                        }
                    }
                }
            }
        }
        Some(Word::plain(op))
    }

    fn parse_simple_command(&mut self) -> Result<SimpleCommand, ParseError> {
        let mut assignments = Vec::new();
        let mut words = Vec::new();
        let mut redirects = Vec::new();
        let start_byte = self.tokens.get(self.pos).map(|t| t.start).unwrap_or(0);
        let mut end_byte = start_byte;

        while let Some(st) = self.tokens.get(self.pos).cloned() {
            if let Some(op) = self.parse_where_operator(&words) {
                words.push(op);
                end_byte = self.tokens[self.pos - 1].end;
                continue;
            }
            match st.token {
                Token::Word(w) => {
                    // Stop at active block keyword terminators (e.g. then, else, end, do, done, fi)
                    if w.is_plain_literal() {
                        if let Some(s) = w.as_literal() {
                            // `}` closes a group only where a command would.
                            if self.is_active_stop(&s) && (s != "}" || words.is_empty()) {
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
                at: self.offset(),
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
            start: start_byte,
            line: self.newlines.partition_point(|n| *n < start_byte) + 1,
            raw,
        })
    }
}

/// Do these tokens after `select` make it a loop?
pub(crate) fn select_starts(name: Option<&Token>, next: Option<&Token>) -> bool {
    let literal = |t: Option<&Token>| match t {
        Some(Token::Word(w)) if w.is_plain_literal() => w.as_literal(),
        _ => None,
    };
    literal(name).is_some_and(|n| is_valid_ident(&n))
        && (matches!(next, Some(Token::Semi | Token::Newline))
            || matches!(literal(next).as_deref(), Some("in" | "do")))
}

/// Split the word lists of a `match` arm at unquoted commas.
fn split_patterns(words: &[Word]) -> Vec<Word> {
    let mut out = Vec::new();
    for w in words {
        let mut cur = Word { parts: Vec::new() };
        for part in &w.parts {
            let WordPart::Literal(s) = part else {
                cur.parts.push(part.clone());
                continue;
            };
            for (i, piece) in s.split(',').enumerate() {
                if i > 0 {
                    out.push(std::mem::replace(&mut cur, Word { parts: Vec::new() }));
                }
                if !piece.is_empty() {
                    cur.parts.push(WordPart::Literal(piece.to_string()));
                }
            }
        }
        out.push(cur);
    }
    out.retain(|w| !w.parts.is_empty());
    out
}

/// `NAME=value`, `NAME+=value` or `NAME[KEY]=value` in its name (with the
/// key and the `+`) and its value.
pub(crate) fn try_split_assignment(word: &Word) -> Option<(String, Word)> {
    let WordPart::Literal(s) = word.parts.first()? else {
        return None;
    };
    let list = s.find(['=', '[']).filter(|at| s[*at..].starts_with('['));
    let eq_pos = match list {
        Some(open) => {
            let chars: Vec<char> = s.chars().collect();
            let end = crate::lexer::subscript_end(&chars, open)?;
            let key: usize = chars[..=end].iter().map(|c| c.len_utf8()).sum();
            let equals = key + usize::from(s[key..].starts_with('+'));
            if !s[equals..].starts_with('=') {
                return None;
            }
            equals
        }
        None => s.find('=')?,
    };
    let name = &s[..eq_pos];
    if !is_valid_ident(name[..list.unwrap_or(eq_pos)].trim_end_matches('+')) || name.ends_with("++")
    {
        return None;
    }
    let mut parts = Vec::new();
    if eq_pos + 1 < s.len() {
        parts.push(WordPart::Literal(s[eq_pos + 1..].to_string()));
    }
    parts.extend(word.parts[1..].iter().cloned());
    Some((name.to_string(), Word { parts }))
}

pub fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
