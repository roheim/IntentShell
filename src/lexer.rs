use crate::ast::FdOp;
use crate::ast::{ParamOp, Word, WordPart};
use crate::pattern::opens_group;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Word(Word),
    Pipe,          // |
    AndAnd,        // &&
    OrOr,          // ||
    Amp,           // &
    Semi,          // ;
    Newline,       // \n
    LParen,        // (
    RParen,        // )
    Gt,            // >
    GtGt,          // >>
    Lt,            // <
    TwoGt,         // 2>
    TwoGtGt,       // 2>>
    TwoGtAmpOne,   // 2>&1
    GtAmpTwo,      // >&2
    AmpGt,         // &>
    AmpGtGt,       // &>>
    HereDoc(Word), // <<WORD and the lines up to WORD
    HereString,
    /// `((...))`: the text between the parentheses.
    Arith(String), // <<<
    /// Any other redirection, as `3>`, `2>|` or `<>`; for `Here` the token of
    /// the here-document or `<<<` follows.
    Fd(u32, FdOp),
    /// `{name}` right before a redirection.
    FdName(String),
}

#[derive(Debug, Clone)]
pub struct SpannedToken {
    pub token: Token,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LexError {
    UnclosedSingleQuote,
    UnclosedDoubleQuote,
    UnclosedBrace,
    UnclosedCmdSubst,
    TrailingBackslash,
    UnclosedList(char),
    BadList(char),
    BadExpansion(String),
    /// A redirection of a descriptor above 99.
    BadDescriptor(String),
    UnclosedHereDoc(String),
    UnclosedBackquote,
}

impl std::fmt::Display for LexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LexError::UnclosedSingleQuote => write!(f, "unclosed single quote"),
            LexError::UnclosedDoubleQuote => write!(f, "unclosed double quote"),
            LexError::UnclosedBrace => write!(f, "unclosed '${{' expansion"),
            LexError::UnclosedCmdSubst => write!(f, "unclosed '$(' command substitution"),
            LexError::TrailingBackslash => write!(f, "trailing backslash"),
            LexError::UnclosedList(c) => write!(f, "unclosed '{c}' in list"),
            LexError::BadList(c) => write!(f, "unexpected '{c}' in list (quote it)"),
            LexError::BadExpansion(raw) => write!(f, "unsupported expansion '{raw}'"),
            LexError::UnclosedHereDoc(word) => {
                write!(f, "here-document is not closed by a line with '{word}'")
            }
            LexError::UnclosedBackquote => write!(f, "unclosed backquote"),
            LexError::BadDescriptor(raw) => {
                write!(f, "'{raw}' is not supported: descriptors go from 0 to 99")
            }
        }
    }
}

pub fn tokenize(input: &str) -> Result<Vec<SpannedToken>, LexError> {
    tokenize_at(input).map_err(|(e, _)| e)
}

/// Like [`tokenize`], but an error comes with the byte offset of the word or
/// `$` expansion it is about.
pub fn tokenize_at(input: &str) -> Result<Vec<SpannedToken>, (LexError, usize)> {
    let chars: Vec<char> = input.chars().collect();
    let byte_offsets: Vec<usize> = input
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(input.len()))
        .collect();
    let mut i = 0;
    let mut tokens: Vec<SpannedToken> = Vec::new();
    // Here-documents whose text starts at the next line.
    let mut pending: Vec<(usize, HereDoc)> = Vec::new();

    while i < chars.len() {
        let c = chars[i];
        // Horizontal whitespace
        if c == ' ' || c == '\t' || c == '\r' {
            i += 1;
            continue;
        }
        // Line continuation
        if c == '\\' && i + 1 < chars.len() && chars[i + 1] == '\n' {
            i += 2;
            continue;
        }
        // Comment
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        let start = byte_offsets[i];
        // Newline
        if c == '\n' {
            i += 1;
            tokens.push(SpannedToken {
                token: Token::Newline,
                start,
                end: byte_offsets[i],
            });
            for (token, doc) in pending.drain(..) {
                let at = tokens[token].start;
                let body = doc.body(&chars, &mut i).map_err(|e| (e, at))?;
                tokens[token].token = Token::HereDoc(body);
            }
            continue;
        }
        if c == '!' && peek(&chars, i + 1) == Some('(') && negates_subshell(&chars, i, &tokens) {
            i += 1;
            tokens.push(SpannedToken {
                token: Token::Word(Word {
                    parts: vec![WordPart::Literal("!".into())],
                }),
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        // What follows `=~` is one regular expression.
        let after_match = matches!(
            tokens.last().map(|t| &t.token),
            Some(Token::Word(w)) if w.as_literal().as_deref() == Some("=~")
        );
        if after_match {
            let word = lex_word(&chars, &mut i, WordMode::Regex).map_err(|e| (e, start))?;
            tokens.push(SpannedToken {
                token: Token::Word(word),
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        // Operators
        if c == ';' {
            i += 1;
            tokens.push(SpannedToken {
                token: Token::Semi,
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        if c == '(' && peek(&chars, i + 1) == Some('(') && arithmetic_may_start(&tokens) {
            if let Some(end) = arithmetic_end(&chars, i + 2) {
                let text = chars[i + 2..end].iter().collect();
                i = end + 2;
                tokens.push(SpannedToken {
                    token: Token::Arith(text),
                    start,
                    end: byte_offsets[i],
                });
                continue;
            }
        }
        if c == '(' {
            i += 1;
            tokens.push(SpannedToken {
                token: Token::LParen,
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        if c == ')' {
            i += 1;
            tokens.push(SpannedToken {
                token: Token::RParen,
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        if c == '|' {
            // `a |& b` is short for `a 2>&1 | b`.
            if peek(&chars, i + 1) == Some('&') {
                for token in [Token::TwoGtAmpOne, Token::Pipe] {
                    tokens.push(SpannedToken {
                        token,
                        start,
                        end: byte_offsets[i + 2],
                    });
                }
                i += 2;
                continue;
            }
            if peek(&chars, i + 1) == Some('|') {
                i += 2;
                tokens.push(SpannedToken {
                    token: Token::OrOr,
                    start,
                    end: byte_offsets[i],
                });
            } else {
                i += 1;
                tokens.push(SpannedToken {
                    token: Token::Pipe,
                    start,
                    end: byte_offsets[i],
                });
            }
            continue;
        }
        if c == '&' {
            if peek(&chars, i + 1) == Some('&') {
                i += 2;
                tokens.push(SpannedToken {
                    token: Token::AndAnd,
                    start,
                    end: byte_offsets[i],
                });
            } else if peek(&chars, i + 1) == Some('>') {
                if peek(&chars, i + 2) == Some('>') {
                    i += 3;
                    tokens.push(SpannedToken {
                        token: Token::AmpGtGt,
                        start,
                        end: byte_offsets[i],
                    });
                } else {
                    i += 2;
                    tokens.push(SpannedToken {
                        token: Token::AmpGt,
                        start,
                        end: byte_offsets[i],
                    });
                }
            } else {
                i += 1;
                tokens.push(SpannedToken {
                    token: Token::Amp,
                    start,
                    end: byte_offsets[i],
                });
            }
            continue;
        }
        if let Some(name) = fd_name(&chars, i) {
            i += name.len() + 2;
            tokens.push(SpannedToken {
                token: Token::FdName(name),
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        if let Some((token, width)) = lex_fd(&chars, i).map_err(|e| (e, start))? {
            i += width;
            tokens.push(SpannedToken {
                token,
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        // `>&2`, also written `1>&2`
        let dup = if c == '1' { i + 1 } else { i };
        if peek(&chars, dup) == Some('>')
            && peek(&chars, dup + 1) == Some('&')
            && peek(&chars, dup + 2) == Some('2')
            && peek(&chars, dup + 3).map_or(true, is_delimiter)
        {
            i = dup + 3;
            tokens.push(SpannedToken {
                token: Token::GtAmpTwo,
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        // `1>` is `>` and `0<` is `<`.
        if matches!(
            (c, peek(&chars, i + 1)),
            ('1', Some('>')) | ('0', Some('<'))
        ) {
            i += 1;
            let (token, width) = match (chars[i], peek(&chars, i + 1)) {
                ('<', _) => (Token::Lt, 1),
                (_, Some('>')) => (Token::GtGt, 2),
                _ => (Token::Gt, 1),
            };
            i += width;
            tokens.push(SpannedToken {
                token,
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        if c == '>' && !at_process_substitution(&chars, i) {
            if peek(&chars, i + 1) == Some('>') {
                i += 2;
                tokens.push(SpannedToken {
                    token: Token::GtGt,
                    start,
                    end: byte_offsets[i],
                });
            } else {
                i += 1;
                tokens.push(SpannedToken {
                    token: Token::Gt,
                    start,
                    end: byte_offsets[i],
                });
            }
            continue;
        }
        if c == '<' && peek(&chars, i + 1) == Some('<') {
            let token = if peek(&chars, i + 2) == Some('<') {
                i += 3;
                Token::HereString
            } else {
                i += 2;
                match HereDoc::open(&chars, &mut i) {
                    Some(doc) => pending.push((tokens.len(), doc)),
                    // No word follows, which the parser reports.
                    None => {
                        tokens.push(SpannedToken {
                            token: Token::Lt,
                            start,
                            end: byte_offsets[i],
                        });
                        continue;
                    }
                }
                Token::HereDoc(Word { parts: Vec::new() })
            };
            tokens.push(SpannedToken {
                token,
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        if c == '<' && !at_process_substitution(&chars, i) {
            i += 1;
            tokens.push(SpannedToken {
                token: Token::Lt,
                start,
                end: byte_offsets[i],
            });
            continue;
        }
        if c == '2' && peek(&chars, i + 1) == Some('>') {
            if peek(&chars, i + 2) == Some('&') && peek(&chars, i + 3) == Some('1') {
                i += 4;
                tokens.push(SpannedToken {
                    token: Token::TwoGtAmpOne,
                    start,
                    end: byte_offsets[i],
                });
                continue;
            } else if peek(&chars, i + 2) == Some('>') {
                i += 3;
                tokens.push(SpannedToken {
                    token: Token::TwoGtGt,
                    start,
                    end: byte_offsets[i],
                });
                continue;
            } else {
                i += 2;
                tokens.push(SpannedToken {
                    token: Token::TwoGt,
                    start,
                    end: byte_offsets[i],
                });
                continue;
            }
        }

        // Word, or a list assignment NAME=[...]
        let list = if starts_command(&tokens) {
            match lex_item_assignment(&chars, &mut i) {
                Ok(None) => lex_list_assignment(&chars, &mut i, true),
                done => done,
            }
        } else if declares(&tokens) {
            lex_list_assignment(&chars, &mut i, false)
        } else {
            Ok(None)
        };
        let word = match list {
            Ok(Some(w)) => Ok(w),
            Ok(None) => lex_word(&chars, &mut i, WordMode::Normal),
            Err(e) => Err(e),
        }
        .map_err(|e| match e {
            // The lexer stops at the `$`.
            LexError::BadExpansion(_) | LexError::UnclosedBrace => (e, byte_offsets[i]),
            _ => (e, start),
        })?;
        tokens.push(SpannedToken {
            token: Token::Word(word),
            start,
            end: byte_offsets[i],
        });
    }

    if let Some((token, doc)) = pending.first() {
        return Err((
            LexError::UnclosedHereDoc(doc.end.clone()),
            tokens[*token].start,
        ));
    }
    Ok(tokens)
}

/// The name in `{name}>file`.
fn fd_name(chars: &[char], i: usize) -> Option<String> {
    if peek(chars, i) != Some('{') {
        return None;
    }
    let len = chars[i..].iter().position(|c| *c == '}')?;
    let name: String = chars[i + 1..i + len].iter().collect();
    let redirects = matches!(peek(chars, i + len + 1), Some('<' | '>'))
        && peek(chars, i + len + 2) != Some('(');
    // Also an item of a list: `{pipe[1]}>&-`.
    let ident = crate::shell::split_item(&name).map_or(name.as_str(), |(list, _)| list);
    (redirects && crate::parser::is_valid_ident(ident)).then_some(name)
}

/// A redirection that has no token of its own, and its width.
fn lex_fd(chars: &[char], i: usize) -> Result<Option<(Token, usize)>, LexError> {
    let mut j = i;
    while peek(chars, j).is_some_and(|d| d.is_ascii_digit()) {
        j += 1;
    }
    let Some(op @ ('<' | '>')) = peek(chars, j) else {
        return Ok(None);
    };
    // `<(` and `>(` start a process substitution.
    if peek(chars, j + 1) == Some('(') {
        return Ok(None);
    }
    let number: String = chars[i..j].iter().collect();
    let fd = match number.as_str() {
        "" => u32::from(op == '>'),
        n => match n.parse() {
            Ok(fd) if fd < 100 => fd,
            _ => return Err(LexError::BadDescriptor(format!("{n}{op}"))),
        },
    };
    let (what, width) = match (op, peek(chars, j + 1)) {
        ('>', Some('>')) => (FdOp::Append, 2),
        ('>', Some('|')) => (FdOp::Clobber, 2),
        ('<', Some('>')) => (FdOp::ReadWrite, 2),
        ('<', Some('<')) => (FdOp::Here, 0),
        (_, Some('&')) => {
            let to = peek(chars, j + 2);
            let end = peek(chars, j + 3).map_or(true, is_delimiter);
            // `2>&1` and `>&2` have tokens of their own.
            if op == '>' && end && matches!((fd, to), (2, Some('1')) | (1, Some('2'))) {
                return Ok(None);
            }
            // `>&FILE` is an old way to write `&>FILE`.
            // The number may be quoted or follow a blank: `<&"$fd"`, `>& 5`.
            let mut word = chars[j + 2..]
                .iter()
                .skip_while(|c| matches!(c, ' ' | '\t' | '"'));
            if !word
                .next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '$'))
            {
                return Ok((op == '>' && number.is_empty()).then_some((Token::AmpGt, 2)));
            }
            (FdOp::Dup, 2)
        }
        ('>', _) => (FdOp::Write, 1),
        _ => (FdOp::Read, 1),
    };
    let common = match what {
        FdOp::Read | FdOp::Here => fd == 0,
        FdOp::Write | FdOp::Append => fd == 1 || fd == 2,
        _ => false,
    };
    // `0<<` still needs its number taken away.
    if common && !(what == FdOp::Here && j > i) {
        return Ok(None);
    }
    Ok(Some((Token::Fd(fd, what), j - i + width)))
}

/// `<<WORD` or `<<-WORD`, waiting for its lines.
struct HereDoc {
    end: String,
    /// `<<-`: leading tabs are removed.
    strip: bool,
    /// The word was quoted, so the text is taken as it is.
    quoted: bool,
}

impl HereDoc {
    /// Read what follows `<<`.
    fn open(chars: &[char], i: &mut usize) -> Option<HereDoc> {
        let strip = peek(chars, *i) == Some('-');
        *i += usize::from(strip);
        while matches!(peek(chars, *i), Some(' ' | '\t')) {
            *i += 1;
        }
        let mut end = String::new();
        let mut quoted = false;
        while let Some(c) = peek(chars, *i).filter(|c| !is_delimiter(*c)) {
            match c {
                '\'' | '"' => {
                    quoted = true;
                    *i += 1;
                    while let Some(d) = peek(chars, *i).filter(|d| *d != c && *d != '\n') {
                        end.push(d);
                        *i += 1;
                    }
                }
                '\\' => {
                    quoted = true;
                    *i += 1;
                    end.extend(peek(chars, *i));
                }
                _ => end.push(c),
            }
            *i += 1;
        }
        (!end.is_empty()).then_some(HereDoc { end, strip, quoted })
    }

    /// The text of the lines from `i` up to the closing word.
    fn lines(&self, chars: &[char], i: &mut usize) -> Result<String, LexError> {
        let mut text = String::new();
        while *i < chars.len() {
            let len = chars[*i..].iter().take_while(|c| **c != '\n').count();
            let mut line: String = chars[*i..*i + len].iter().collect();
            *i = (*i + len + 1).min(chars.len());
            if self.strip {
                line = line.trim_start_matches('\t').to_string();
            }
            if line.trim_end_matches('\r') == self.end {
                return Ok(text);
            }
            text.push_str(&line);
            text.push('\n');
        }
        Err(LexError::UnclosedHereDoc(self.end.clone()))
    }

    fn body(&self, chars: &[char], i: &mut usize) -> Result<Word, LexError> {
        let text = self.lines(chars, i)?;
        let part = if self.quoted {
            WordPart::SingleQuoted(text)
        } else {
            let chars: Vec<char> = text.chars().collect();
            WordPart::DoubleQuoted(lex_text(&chars, &mut 0, false)?)
        };
        Ok(Word { parts: vec![part] })
    }
}

/// Text between backquotes: a command substitution.
fn lex_backquote(chars: &[char], i: &mut usize) -> Result<WordPart, LexError> {
    let mut cmd = String::new();
    let mut j = *i + 1;
    while let Some(c) = peek(chars, j) {
        match (c, peek(chars, j + 1)) {
            ('`', _) => {
                *i = j + 1;
                return Ok(WordPart::CmdSubst(cmd));
            }
            ('\\', Some(next @ ('`' | '$' | '\\'))) => {
                cmd.push(next);
                j += 2;
            }
            _ => {
                cmd.push(c);
                j += 1;
            }
        }
    }
    Err(LexError::UnclosedBackquote)
}

fn peek(chars: &[char], idx: usize) -> Option<char> {
    chars.get(idx).copied()
}

fn is_delimiter(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\r' | '\n' | '|' | '&' | ';' | '>' | '<' | '(' | ')'
    )
}

/// Is `((` here arithmetic: a command of its own, or the head of `for`?
fn arithmetic_may_start(tokens: &[SpannedToken]) -> bool {
    let after_for = matches!(
        tokens.last().map(|t| &t.token),
        Some(Token::Word(w)) if w.is_plain_literal() && w.as_literal().as_deref() == Some("for")
    );
    after_for || starts_command(tokens)
}

/// Where the `))` is that closes a `((` whose inside starts at `from`. Two
/// subshells, as in `((a); b)`, have none.
pub(crate) fn arithmetic_end(chars: &[char], from: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in chars.iter().enumerate().skip(from) {
        match c {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ')' => return (peek(chars, i + 1) == Some(')')).then_some(i),
            _ => {}
        }
    }
    None
}

/// Can the next word be the first word of a command (or an assignment)?
fn starts_command(tokens: &[SpannedToken]) -> bool {
    for t in tokens.iter().rev() {
        return match &t.token {
            Token::Newline
            | Token::Semi
            | Token::Pipe
            | Token::AndAnd
            | Token::OrOr
            | Token::Amp
            | Token::LParen
            | Token::RParen => true,
            Token::Word(w)
                if w.is_plain_literal() && w.as_literal().is_some_and(|s| opens_body(&s)) =>
            {
                true
            }
            // Look past earlier assignments: a=1 b=[x y]
            Token::Word(w) if crate::parser::try_split_assignment(w).is_some() => continue,
            _ => false,
        };
    }
    true
}

/// Reserved words that are followed by a command.
pub(crate) fn opens_body(word: &str) -> bool {
    matches!(
        word,
        "if" | "then"
            | "elif"
            | "else"
            | "while"
            | "until"
            | "do"
            | "try"
            | "catch"
            | "!"
            | "{"
            | "time"
            | "coproc"
    )
}

/// Is the next word an argument of `declare` or a command like it?
fn declares(tokens: &[SpannedToken]) -> bool {
    let start = tokens
        .iter()
        .rposition(|t| !matches!(t.token, Token::Word(_)))
        .map_or(0, |i| i + 1);
    let words = tokens[start..].iter().filter_map(|t| match &t.token {
        Token::Word(w) => w.as_literal(),
        _ => None,
    });
    let mut words = words.skip_while(|w| opens_body(w));
    words.next().is_some_and(|w| {
        matches!(
            w.as_str(),
            "declare" | "typeset" | "local" | "readonly" | "export"
        )
    })
}

/// Index of the `]` that closes the `[` at `open`.
pub(crate) fn subscript_end(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = open;
    while j < chars.len() {
        match chars[j] {
            '\n' => return None,
            '\\' => j += 1,
            '[' => depth += 1,
            ']' if depth == 1 => return Some(j),
            ']' => depth -= 1,
            quote @ ('\'' | '"') => {
                j += 1 + chars[j + 1..].iter().position(|c| *c == quote)?;
            }
            '$' => {
                let mut k = j;
                if matches!(lex_dollar(chars, &mut k, false), Ok(Some(_))) {
                    j = k - 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The key between the brackets of a list with names.
pub(crate) fn lex_key(chars: &[char]) -> Result<Word, LexError> {
    lex_word(chars, &mut 0, WordMode::Operand)
}

/// The end of the variable name that starts at `j`.
fn name_end(chars: &[char], mut j: usize) -> usize {
    while peek(chars, j).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
        j += 1;
    }
    j
}

/// Lex `NAME[KEY]=value` or `NAME[KEY]+=value`; `None` for anything else.
fn lex_item_assignment(chars: &[char], i: &mut usize) -> Result<Option<Word>, LexError> {
    let open = name_end(chars, *i);
    let name: String = chars[*i..open].iter().collect();
    if peek(chars, open) != Some('[') || !crate::parser::is_valid_ident(&name) {
        return Ok(None);
    }
    let Some(close) = subscript_end(chars, open).filter(|close| *close > open + 1) else {
        return Ok(None);
    };
    let equals = close + 1 + usize::from(peek(chars, close + 1) == Some('+'));
    if peek(chars, equals) != Some('=') {
        return Ok(None);
    }
    let head: String = chars[*i..=equals].iter().collect();
    *i = equals + 1;
    let mut parts = vec![WordPart::Literal(head)];
    if peek(chars, *i).is_some_and(|c| !is_delimiter(c)) {
        parts.extend(lex_word(chars, i, WordMode::Normal)?.parts);
    }
    Ok(Some(Word { parts }))
}

/// Lex `NAME=(a b c)`, or with `brackets` also `NAME=[a b c]`. Returns `None`,
/// leaving `i` alone, for anything else, including a value that goes on after
/// the bracket such as `x=[ab]*`.
fn lex_list_assignment(
    chars: &[char],
    i: &mut usize,
    brackets: bool,
) -> Result<Option<Word>, LexError> {
    let mut j = name_end(chars, *i);
    // `NAME=[...]` or `NAME+=[...]`.
    let appends = peek(chars, j) == Some('+');
    j += usize::from(appends);
    let name: String = chars[*i..j].iter().collect();
    if !crate::parser::is_valid_ident(name.strip_suffix('+').unwrap_or(&name))
        || peek(chars, j) != Some('=')
    {
        return Ok(None);
    }
    let (open, close) = match peek(chars, j + 1) {
        Some('[') if brackets => ('[', ']'),
        Some('(') => ('(', ')'),
        _ => return Ok(None),
    };
    j += 2;
    let mut items: Vec<(Option<Word>, Word)> = Vec::new();
    loop {
        match peek(chars, j) {
            None => return Err(LexError::UnclosedList(open)),
            Some(' ' | '\t' | '\r' | '\n') => j += 1,
            Some('\\') if peek(chars, j + 1) == Some('\n') => j += 2,
            Some('#') => {
                while peek(chars, j).is_some_and(|c| c != '\n') {
                    j += 1;
                }
            }
            Some(c) if c == close => break,
            // `[key]=value`
            Some('[') if open == '(' && pair_end(chars, j).is_some() => {
                let end = pair_end(chars, j).unwrap_or(j);
                let key = lex_word(&chars[j + 1..end], &mut 0, WordMode::Operand)?;
                j = end + 2;
                let value = match peek(chars, j) {
                    Some(c) if !is_delimiter(c) => lex_word(chars, &mut j, WordMode::Normal)?,
                    _ => Word { parts: Vec::new() },
                };
                items.push((Some(key), value));
            }
            Some(c) if is_delimiter(c) && !at_process_substitution(chars, j) => {
                return Err(LexError::BadList(c));
            }
            Some(_) => {
                let mode = match open {
                    '[' => WordMode::ListItem,
                    _ => WordMode::Normal,
                };
                items.push((None, lex_word(chars, &mut j, mode)?));
            }
        }
    }
    j += 1;
    if peek(chars, j).is_some_and(|c| !is_delimiter(c)) {
        return Ok(None);
    }
    *i = j;
    let value = if items.iter().any(|(key, _)| key.is_some()) {
        WordPart::Pairs(items)
    } else {
        WordPart::List {
            items: items.into_iter().map(|(_, value)| value).collect(),
            brackets: open == '[',
        }
    };
    Ok(Some(Word {
        parts: vec![WordPart::Literal(format!("{name}=")), value],
    }))
}

/// The `]` of the `[key]=` that starts at `j`.
fn pair_end(chars: &[char], j: usize) -> Option<usize> {
    subscript_end(chars, j).filter(|end| *end > j + 1 && peek(chars, end + 1) == Some('='))
}

#[derive(Clone, Copy, PartialEq)]
enum WordMode {
    /// Ends at whitespace or an operator.
    Normal,
    /// Like `Normal`, but also ends at the `]` that closes the list.
    ListItem,
    /// The whole input is one word (the operand of `${name%operand}`).
    Operand,
    /// The regular expression after `=~`, where `(`, `)` and `|` are its own.
    Regex,
}

/// Where the `)` is that closes the `(` at `open`, on the same line.
fn group_end(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut i = open;
    while let Some(c) = peek(chars, i).filter(|c| *c != '\n') {
        match (quote, c) {
            (Some(q), _) if q == c => quote = None,
            (None | Some('"'), '\\') => i += 1,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Is the `!(` at `i` the negation of a subshell, and not a pattern?
fn negates_subshell(chars: &[char], i: usize, tokens: &[SpannedToken]) -> bool {
    let is = |t: &SpannedToken, word: &str| matches!(&t.token, Token::Word(w) if w.as_literal().as_deref() == Some(word));
    if tokens.last().is_some_and(|t| is(t, "[[")) {
        return true;
    }
    // An arm of `case` looks like `!(a|b)) ...`.
    let arm = tokens.iter().any(|t| is(t, "case"))
        && group_end(chars, i + 1).is_some_and(|end| peek(chars, end + 1) == Some(')'));
    starts_command(tokens) && !arm
}

fn at_process_substitution(chars: &[char], i: usize) -> bool {
    matches!(peek(chars, i), Some('<' | '>')) && peek(chars, i + 1) == Some('(')
}

fn lex_word(chars: &[char], i: &mut usize, mode: WordMode) -> Result<Word, LexError> {
    let mut parts: Vec<WordPart> = Vec::new();
    let mut lit = String::new();
    let mut brackets = 0usize;
    // Groups such as `@(a|b)` that are open here.
    let mut groups = 0usize;

    let flush = |lit: &mut String, parts: &mut Vec<WordPart>| {
        if !lit.is_empty() {
            parts.push(WordPart::Literal(std::mem::take(lit)));
        }
    };

    // `<(command)` and `>(command)` start a word.
    if mode != WordMode::Operand && at_process_substitution(chars, *i) {
        let reads = chars[*i] == '>';
        if let Some(WordPart::CmdSubst(command)) = lex_dollar(chars, i, false)? {
            parts.push(WordPart::ProcSubst { reads, command });
        }
    }

    while *i < chars.len() {
        let c = chars[*i];
        if mode == WordMode::Regex {
            match c {
                '(' => brackets += 1,
                ')' if brackets > 0 => brackets -= 1,
                _ => {}
            }
            // Inside its parentheses nothing but the end of a line ends it.
            let inside = brackets > 0 && !matches!(c, '\n' | '\r');
            if is_delimiter(c) && !matches!(c, '(' | ')' | '|') && !inside {
                break;
            }
            // Backslashes reach the regular expression.
            if c == '\\' && *i + 1 < chars.len() {
                lit.push(c);
                lit.push(chars[*i + 1]);
                *i += 2;
                continue;
            }
        } else if groups > 0 {
            match c {
                '(' => groups += 1,
                ')' => groups -= 1,
                _ => {}
            }
        } else if opens_group(c, peek(chars, *i + 1)) && group_end(chars, *i + 1).is_some() {
            groups = 1;
            lit.extend([c, '(']);
            *i += 2;
            continue;
        } else if mode != WordMode::Operand && is_delimiter(c) {
            break;
        }
        if mode == WordMode::ListItem {
            match c {
                '[' => brackets += 1,
                ']' if brackets == 0 => break,
                ']' => brackets -= 1,
                _ => {}
            }
        }
        match c {
            '\\' => {
                if *i + 1 >= chars.len() {
                    return Err(LexError::TrailingBackslash);
                }
                let next = chars[*i + 1];
                if next == '\n' {
                    *i += 2;
                    continue;
                }
                // In `${p//\//-}` the slash is escaped on Windows too: there it
                // would otherwise end the pattern.
                let slash_in_operand = mode == WordMode::Operand && next == '/';
                if !backslash_escapes(next) && !slash_in_operand {
                    // Windows path separator, e.g. C:\Users\me
                    lit.push('\\');
                    *i += 1;
                    continue;
                }
                *i += 2;
                if mode == WordMode::Operand
                    || matches!(next, '*' | '?' | '[' | ']' | '{' | '}' | ',')
                    || (groups > 0 && matches!(next, '(' | ')' | '|'))
                {
                    // Keep the character from acting as a pattern.
                    flush(&mut lit, &mut parts);
                    parts.push(WordPart::SingleQuoted(next.to_string()));
                } else {
                    lit.push(next);
                }
            }
            '\'' if mode == WordMode::Operand && !chars[*i + 1..].contains(&'\'') => {
                lit.push(c);
                *i += 1;
            }
            '\'' => {
                flush(&mut lit, &mut parts);
                *i += 1;
                let mut sq = String::new();
                let mut closed = false;
                while *i < chars.len() {
                    if chars[*i] == '\'' {
                        *i += 1;
                        closed = true;
                        break;
                    }
                    sq.push(chars[*i]);
                    *i += 1;
                }
                if !closed {
                    return Err(LexError::UnclosedSingleQuote);
                }
                parts.push(WordPart::SingleQuoted(sq));
            }
            '"' => {
                flush(&mut lit, &mut parts);
                let inner = lex_double_quoted(chars, i)?;
                parts.push(WordPart::DoubleQuoted(inner));
            }
            '`' => {
                flush(&mut lit, &mut parts);
                parts.push(lex_backquote(chars, i)?);
            }
            '$' if peek(chars, *i + 1) == Some('\'') => {
                flush(&mut lit, &mut parts);
                *i += 2;
                parts.push(WordPart::SingleQuoted(lex_ansi_quoted(chars, i)?));
            }
            '$' => {
                if let Some(var_part) = lex_dollar(chars, i, false)? {
                    flush(&mut lit, &mut parts);
                    parts.push(var_part);
                } else {
                    lit.push('$');
                    *i += 1;
                }
            }
            _ => {
                lit.push(c);
                *i += 1;
            }
        }
    }

    flush(&mut lit, &mut parts);
    Ok(Word { parts })
}

/// The rest of `$'...'`, where backslash escapes are decoded.
fn lex_ansi_quoted(chars: &[char], i: &mut usize) -> Result<String, LexError> {
    let (text, closed) = decode_ansi(chars, i, true);
    closed.then_some(text).ok_or(LexError::UnclosedSingleQuote)
}

/// `text` with the backslash escapes of `$'...'` decoded.
pub(crate) fn decode_escapes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    decode_ansi(&chars, &mut 0, false).0
}

/// Decode up to the closing quote, or with `quoted` false to the end. The
/// second result tells if there was a closing quote.
fn decode_ansi(chars: &[char], i: &mut usize, quoted: bool) -> (String, bool) {
    let mut out = String::new();
    while let Some(&c) = chars.get(*i) {
        *i += 1;
        if c == '\'' && quoted {
            return (out, true);
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(&e) = chars.get(*i) else {
            out.push(c);
            break;
        };
        *i += 1;
        // Up to `most` digits of `radix`, after those already read.
        let mut number = |radix: u32, most: usize, mut value: u32, mut read: usize| {
            while read < most {
                let Some(d) = chars.get(*i).and_then(|c| c.to_digit(radix)) else {
                    break;
                };
                value = value * radix + d;
                read += 1;
                *i += 1;
            }
            (read > 0).then(|| char::from_u32(value)).flatten()
        };
        let decoded = match e {
            'n' => Some('\n'),
            't' => Some('\t'),
            'r' => Some('\r'),
            'a' => Some('\x07'),
            'b' => Some('\x08'),
            'e' | 'E' => Some('\x1b'),
            'f' => Some('\x0c'),
            'v' => Some('\x0b'),
            '\\' | '\'' | '"' | '?' => Some(e),
            'x' => number(16, 2, 0, 0),
            'u' => number(16, 4, 0, 0),
            '0'..='7' => number(8, 3, e.to_digit(8).unwrap_or(0), 1),
            _ => None,
        };
        match decoded {
            Some(d) => out.push(d),
            // Not an escape: keep both characters.
            None => out.extend(['\\', e]),
        }
    }
    (out, false)
}

fn lex_double_quoted(chars: &[char], i: &mut usize) -> Result<Vec<WordPart>, LexError> {
    *i += 1; // skip opening "
    let parts = lex_quoted_text(chars, i)?;
    if *i >= chars.len() {
        return Err(LexError::UnclosedDoubleQuote);
    }
    *i += 1; // closing "
    Ok(parts)
}

/// Text with double-quote rules, up to an unescaped `"` or the end of input.
pub(crate) fn lex_quoted_text(chars: &[char], i: &mut usize) -> Result<Vec<WordPart>, LexError> {
    lex_text(chars, i, true)
}

/// As [`lex_quoted_text`]; in a here-document `"` is an ordinary character.
fn lex_text(chars: &[char], i: &mut usize, quoted: bool) -> Result<Vec<WordPart>, LexError> {
    let mut parts = Vec::new();
    let mut lit = String::new();

    let flush = |lit: &mut String, parts: &mut Vec<WordPart>| {
        if !lit.is_empty() {
            parts.push(WordPart::Literal(std::mem::take(lit)));
        }
    };

    while *i < chars.len() {
        let c = chars[*i];
        if c == '"' && quoted {
            break;
        }
        if c == '`' {
            flush(&mut lit, &mut parts);
            parts.push(lex_backquote(chars, i)?);
            continue;
        }
        if c == '\\' && *i + 1 < chars.len() {
            let next = chars[*i + 1];
            match next {
                '"' | '$' | '`' if quoted || next != '"' => {
                    lit.push(next);
                    *i += 2;
                    continue;
                }
                // On Windows a doubled backslash is kept as written (UNC paths).
                '\\' if !cfg!(windows) => {
                    lit.push(next);
                    *i += 2;
                    continue;
                }
                '\n' => {
                    *i += 2;
                    continue;
                }
                _ => {
                    lit.push('\\');
                    lit.push(next);
                    *i += 2;
                    continue;
                }
            }
        }
        if c == '$' {
            if let Some(var_part) = lex_dollar(chars, i, true)? {
                flush(&mut lit, &mut parts);
                parts.push(var_part);
                continue;
            }
        }
        lit.push(c);
        *i += 1;
    }

    flush(&mut lit, &mut parts);
    Ok(parts)
}

/// Index of the `}` that closes a `${` whose contents start at `j`.
fn find_brace_end(chars: &[char], mut j: usize, quoted: bool) -> Option<usize> {
    while j < chars.len() {
        match chars[j] {
            '}' => return Some(j),
            '\\' => j += 1,
            '$' if !quoted && chars.get(j + 1) == Some(&'\'') => {
                let mut k = j + 2;
                if lex_ansi_quoted(chars, &mut k).is_ok() {
                    j = k - 1;
                }
            }
            '\'' if !quoted => {
                if let Some(n) = chars[j + 1..].iter().position(|c| *c == '\'') {
                    j += n + 1;
                }
            }
            '"' => {
                let mut k = j;
                if lex_double_quoted(chars, &mut k).is_ok() {
                    j = k - 1;
                }
            }
            '$' => {
                let mut k = j;
                if matches!(lex_dollar(chars, &mut k, quoted), Ok(Some(_))) {
                    j = k - 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// The inside of `${...}`.
fn parse_braced(inner: &[char], quoted: bool) -> Result<WordPart, LexError> {
    let raw = format!("${{{}}}", inner.iter().collect::<String>());
    let bad = || LexError::BadExpansion(raw.clone());
    let name_len = |s: &[char]| match s.first() {
        Some(c) if c.is_ascii_digit() => s.iter().take_while(|c| c.is_ascii_digit()).count(),
        Some(c) if c.is_ascii_alphabetic() || *c == '_' => s
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
            .count(),
        Some('?' | '$' | '#' | '@' | '*' | '!' | '-') => 1,
        _ => 0,
    };
    let param = |name: &[char], op: ParamOp| WordPart::Param {
        name: name.iter().collect(),
        op,
        raw: raw.clone(),
    };

    if inner.len() > 1 && inner[0] == '#' && name_len(&inner[1..]) == inner.len() - 1 {
        return Ok(param(&inner[1..], ParamOp::Length));
    }
    // `${!name}`; `${!}` is the last background job.
    if inner.len() > 2 && inner[0] == '!' && name_len(&inner[1..]) == inner.len() - 2 {
        if let Some(last @ ('*' | '@')) = inner.last() {
            let star = *last == '*';
            return Ok(param(&inner[1..inner.len() - 1], ParamOp::Names { star }));
        }
    }
    if inner.len() > 1 && inner[0] == '!' && name_len(&inner[1..]) == inner.len() - 1 {
        return Ok(param(&inner[1..], ParamOp::Indirect));
    }
    // `${#name[...]}` and `${!name[@]}`.
    if inner.len() > 1 && matches!(inner[0], '#' | '!') {
        let n = name_len(&inner[1..]);
        let (name, rest) = inner[1..].split_at(n);
        if n > 0 && rest.first() == Some(&'[') && subscript_end(rest, 0) == Some(rest.len() - 1) {
            let index: String = rest[1..rest.len() - 1].iter().collect();
            let op = match (inner[0], index.as_str()) {
                ('#', "@" | "*") => ParamOp::Count,
                ('#', _) if !index.is_empty() => ParamOp::Item {
                    index,
                    op: Box::new(ParamOp::Length),
                },
                ('!', "@" | "*") => ParamOp::Keys { star: index == "*" },
                _ => return Err(bad()),
            };
            return Ok(param(name, op));
        }
    }
    let n = name_len(inner);
    if n == 0 {
        return Err(bad());
    }
    let (name, rest) = inner.split_at(n);
    if rest.is_empty() {
        return Ok(WordPart::Var(name.iter().collect()));
    }
    // `${name[...]}`, which may have another operator behind it.
    if rest[0] == '[' && name[0] != '@' && name[0] != '*' {
        let end = subscript_end(rest, 0)
            .filter(|end| *end > 1)
            .ok_or_else(bad)?;
        let index: String = rest[1..end].iter().collect();
        let op = match &rest[end + 1..] {
            [] => None,
            more => Some(Box::new(param_op(more, quoted).ok_or_else(bad)??)),
        };
        let op = match (index.as_str(), op) {
            ("@" | "*", op) => ParamOp::All {
                star: index == "*",
                op,
            },
            (_, Some(op)) => ParamOp::Item { index, op },
            (_, None) => ParamOp::Index(index),
        };
        return Ok(param(name, op));
    }
    let op = param_op(rest, quoted).ok_or_else(bad)??;
    Ok(param(name, op))
}

/// The operator that follows the name in `${...}`, or `None` if there is no
/// such one.
fn param_op(rest: &[char], quoted: bool) -> Option<Result<ParamOp, LexError>> {
    let parse = || -> Result<Option<ParamOp>, LexError> {
        // Patterns keep their own quoting even inside double quotes.
        let pattern = |s: &[char]| lex_word(s, &mut 0, WordMode::Operand);
        let text = |s: &[char]| {
            if quoted {
                let mut i = 0;
                let mut parts = Vec::new();
                while i < s.len() {
                    if s[i] == '"' {
                        i += 1;
                        continue;
                    }
                    parts.extend(lex_quoted_text(s, &mut i)?);
                }
                Ok(Word {
                    parts: vec![WordPart::DoubleQuoted(parts)],
                })
            } else {
                lex_word(s, &mut 0, WordMode::Operand)
            }
        };
        let op = match (rest[0], rest.get(1)) {
            (':', Some('-')) => ParamOp::Default(text(&rest[2..])?),
            (':', Some('=')) => ParamOp::Assign(text(&rest[2..])?),
            (':', Some('+')) => ParamOp::Alternative(text(&rest[2..])?),
            (':', Some('?')) => ParamOp::Required(text(&rest[2..])?),
            (c @ ('-' | '=' | '+' | '?'), _) => {
                let word = text(&rest[1..])?;
                ParamOp::IfUnset(Box::new(match c {
                    '-' => ParamOp::Default(word),
                    '=' => ParamOp::Assign(word),
                    '+' => ParamOp::Alternative(word),
                    _ => ParamOp::Required(word),
                }))
            }
            (':', Some(_)) => {
                let body: String = rest[1..].iter().collect();
                let cut = find_colon(&body);
                ParamOp::Substring {
                    offset: body[..cut.unwrap_or(body.len())].to_string(),
                    length: cut.map(|c| body[c + 1..].to_string()),
                }
            }
            ('^' | ',', next) => {
                let all = next == Some(&rest[0]);
                let body = &rest[if all { 2 } else { 1 }..];
                ParamOp::Case {
                    upper: rest[0] == '^',
                    all,
                    pattern: (!body.is_empty()).then(|| pattern(body)).transpose()?,
                }
            }
            ('@', Some(&c @ ('Q' | 'U' | 'L' | 'u' | 'A' | 'E' | 'K' | 'a' | 'k')))
                if rest.len() == 2 =>
            {
                ParamOp::Transform(c)
            }
            ('#' | '%', next) => {
                let longest = next == Some(&rest[0]);
                let pattern = pattern(&rest[if longest { 2 } else { 1 }..])?;
                if rest[0] == '#' {
                    ParamOp::TrimStart { pattern, longest }
                } else {
                    ParamOp::TrimEnd { pattern, longest }
                }
            }
            ('/', next) => {
                let all = next == Some(&'/');
                let anchor = next.copied().filter(|c| matches!(c, '#' | '%'));
                let body = &rest[if all || anchor.is_some() { 2 } else { 1 }..];
                let cut = find_slash(body);
                let with = match cut {
                    Some(c) => text(&body[c + 1..])?,
                    None => Word { parts: Vec::new() },
                };
                ParamOp::Replace {
                    anchor,
                    pattern: pattern(&body[..cut.unwrap_or(body.len())])?,
                    with,
                    all,
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(op))
    };
    parse().transpose()
}

/// The `:` between offset and length, past any in parentheses or a `?:`.
fn find_colon(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '(' | '{' | '?' => depth += 1,
            ')' | '}' => depth -= 1,
            ':' if depth > 0 => depth -= 1,
            ':' => return Some(i),
            _ => {}
        }
    }
    None
}

/// The `/` between pattern and replacement: the first one that is not quoted.
fn find_slash(s: &[char]) -> Option<usize> {
    let mut j = 0;
    while j < s.len() {
        match s[j] {
            '/' => return Some(j),
            '\\' => j += 1,
            '\'' => {
                if let Some(n) = s[j + 1..].iter().position(|c| *c == '\'') {
                    j += n + 1;
                }
            }
            '"' => {
                let mut k = j;
                if lex_double_quoted(s, &mut k).is_ok() {
                    j = k - 1;
                }
            }
            '$' => {
                let mut k = j;
                if matches!(lex_dollar(s, &mut k, false), Ok(Some(_))) {
                    j = k - 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// `quoted` is true inside double quotes, where `'` is an ordinary character.
fn lex_dollar(chars: &[char], i: &mut usize, quoted: bool) -> Result<Option<WordPart>, LexError> {
    let next = match peek(chars, *i + 1) {
        Some(c) => c,
        None => return Ok(None),
    };

    // Arithmetic expansion $((...))
    if next == '(' && peek(chars, *i + 2) == Some('(') {
        let mut j = *i + 3;
        let mut depth = 1usize;
        while j < chars.len() {
            match chars[j] {
                '(' => depth += 1,
                ')' => {
                    if depth == 1 {
                        if peek(chars, j + 1) == Some(')') {
                            let expr: String = chars[*i + 3..j].iter().collect();
                            *i = j + 2;
                            return Ok(Some(WordPart::Arith(expr)));
                        }
                        break; // `$((cmd) ...)`: command substitution
                    }
                    depth -= 1;
                }
                _ => {}
            }
            j += 1;
        }
    }

    // Command substitution $(...)
    if next == '(' {
        *i += 2;
        let mut depth = 1usize;
        let mut cmd = String::new();
        let mut in_single = false;
        let mut in_double = false;
        let mut docs: Vec<HereDoc> = Vec::new();
        while *i < chars.len() {
            let c = chars[*i];
            if !in_single && !in_double {
                // Their text may hold quotes and parentheses that do not count.
                if c == '<' && peek(chars, *i + 1) == Some('<') {
                    let mut j = *i + 2;
                    if peek(chars, j) != Some('<') {
                        docs.extend(HereDoc::open(chars, &mut j));
                    } else {
                        j += 1;
                    }
                    cmd.extend(&chars[*i..j]);
                    *i = j;
                    continue;
                }
                if c == '\n' && !docs.is_empty() {
                    cmd.push(c);
                    *i += 1;
                    let from = *i;
                    for doc in docs.drain(..) {
                        doc.lines(chars, i)?;
                    }
                    cmd.extend(&chars[from..*i]);
                    continue;
                }
            }
            if in_single {
                cmd.push(c);
                if c == '\'' {
                    in_single = false;
                }
                *i += 1;
                continue;
            }
            if in_double {
                cmd.push(c);
                if c == '\\' && *i + 1 < chars.len() {
                    cmd.push(chars[*i + 1]);
                    *i += 2;
                    continue;
                }
                if c == '"' {
                    in_double = false;
                }
                *i += 1;
                continue;
            }
            if c == '\\' && *i + 1 < chars.len() {
                cmd.push(c);
                cmd.push(chars[*i + 1]);
                *i += 2;
                continue;
            }
            // `$$` is a parameter, and `$'...'` may hold `\'`.
            if c == '$' && matches!(chars.get(*i + 1), Some('$' | '\'')) {
                let mut k = *i + 2;
                if chars[*i + 1] == '\'' {
                    lex_ansi_quoted(chars, &mut k)?;
                }
                cmd.extend(&chars[*i..k]);
                *i = k;
                continue;
            }
            if c == '\'' {
                in_single = true;
                cmd.push(c);
                *i += 1;
                continue;
            }
            if c == '"' {
                in_double = true;
                cmd.push(c);
                *i += 1;
                continue;
            }
            if c == '(' {
                depth += 1;
                cmd.push(c);
                *i += 1;
                continue;
            }
            if c == ')' {
                depth -= 1;
                if depth == 0 {
                    *i += 1;
                    return Ok(Some(WordPart::CmdSubst(cmd)));
                }
                cmd.push(c);
                *i += 1;
                continue;
            }
            cmd.push(c);
            *i += 1;
        }
        return Err(LexError::UnclosedCmdSubst);
    }

    // Braced variable ${VAR} or ${VAR<operator>...}
    if next == '{' {
        let start = *i + 2;
        let end = find_brace_end(chars, start, quoted).ok_or(LexError::UnclosedBrace)?;
        let part = parse_braced(&chars[start..end], quoted)?;
        *i = end + 1;
        return Ok(Some(part));
    }

    // Special vars
    if matches!(next, '?' | '$' | '#' | '@' | '*' | '!' | '-') || next.is_ascii_digit() {
        *i += 2;
        return Ok(Some(WordPart::Var(next.to_string())));
    }

    // Regular identifier
    if next.is_ascii_alphabetic() || next == '_' {
        *i += 1;
        let mut name = String::new();
        while *i < chars.len() && (chars[*i].is_ascii_alphanumeric() || chars[*i] == '_') {
            name.push(chars[*i]);
            *i += 1;
        }
        return Ok(Some(WordPart::Var(name)));
    }

    Ok(None)
}

/// Returns true if the input has an unclosed quote, substitution, or trailing backslash.
pub fn needs_continuation(input: &str) -> bool {
    match tokenize(input) {
        Err(
            LexError::UnclosedSingleQuote
            | LexError::UnclosedDoubleQuote
            | LexError::UnclosedBrace
            | LexError::UnclosedCmdSubst
            | LexError::UnclosedList(_)
            | LexError::TrailingBackslash
            | LexError::UnclosedHereDoc(_)
            | LexError::UnclosedBackquote,
        ) => true,
        Err(_) => false,
        Ok(tokens) => {
            if let Some(last) = tokens.last() {
                if matches!(last.token, Token::Pipe | Token::AndAnd | Token::OrOr) {
                    return true;
                }
            }
            // Check unbalanced control-flow blocks (if/for/while/fn/match/try vs end)
            let mut depth: isize = 0;
            let mut at_stmt_start = true;
            // After the first line of a loop, where `{` takes the place of `do`.
            let mut loop_head = false;
            // After `function`, whose name comes before the body.
            let mut naming = false;
            // The `)` after a pattern of `case` closes no `(`.
            // For each open `case`, how many `(` were open before it.
            let (mut cases, mut parens) = (Vec::new(), 0usize);
            // `name()` still needs its body.
            let filled: Vec<&Token> = tokens
                .iter()
                .map(|t| &t.token)
                .filter(|t| **t != Token::Newline)
                .collect();
            if matches!(
                filled.as_slice(),
                [.., Token::Word(_), Token::LParen, Token::RParen]
            ) {
                return true;
            }
            for (i, st) in tokens.iter().enumerate() {
                let next = |n: usize| tokens.get(i + n).map(|t| &t.token);
                match &st.token {
                    Token::Semi | Token::Newline | Token::AndAnd | Token::OrOr | Token::Pipe => {
                        loop_head &= st.token == Token::Semi;
                        at_stmt_start = true;
                    }
                    Token::LParen => {
                        parens += 1;
                        depth += 1;
                        at_stmt_start = true;
                    }
                    Token::RParen => {
                        if cases.last().map_or(true, |before| parens > *before) {
                            depth -= isize::from(depth > 0);
                            parens = parens.saturating_sub(1);
                        }
                        at_stmt_start = true;
                    }
                    Token::Word(w) => {
                        if let Some(s) = w.as_literal().filter(|_| w.is_plain_literal()) {
                            if naming {
                                naming = false;
                                at_stmt_start = true;
                            } else if at_stmt_start && s == "function" {
                                naming = true;
                                if tokens.iter().skip(i + 2).all(|t| t.token == Token::Newline) {
                                    return true;
                                }
                            } else if at_stmt_start
                                && matches!(next(1), Some(Token::Word(w)) if w.as_literal().as_deref() == Some("{"))
                                && matches!(i.checked_sub(1).map(|p| &tokens[p].token), Some(Token::Word(w)) if w.as_literal().as_deref() == Some("coproc"))
                            {
                                // The name before the block of `coproc`.
                            } else if at_stmt_start && s == "{" && loop_head {
                                loop_head = false;
                            } else if at_stmt_start && s == "case" {
                                cases.push(parens);
                                depth += 1;
                                at_stmt_start = false;
                            } else if s == "esac" && cases.pop().is_some() {
                                depth -= isize::from(depth > 0);
                            } else if at_stmt_start
                                && (matches!(
                                    s.as_str(),
                                    "if" | "for" | "while" | "until" | "fn" | "match" | "try" | "{"
                                ) || (s == "select"
                                    && crate::parser::select_starts(next(1), next(2))))
                            {
                                depth += 1;
                                loop_head = matches!(s.as_str(), "for" | "select");
                                at_stmt_start = matches!(s.as_str(), "try" | "{");
                            } else if depth > 0 && matches!(s.as_str(), "end" | "fi" | "done" | "}")
                            {
                                depth -= 1;
                                at_stmt_start = true;
                            } else {
                                loop_head &= !(at_stmt_start && s == "do");
                                at_stmt_start = opens_body(&s);
                            }
                        } else {
                            at_stmt_start = false;
                        }
                    }
                    _ => {
                        at_stmt_start = false;
                    }
                }
            }
            depth > 0
        }
    }
}

/// Does an unquoted backslash escape `next`? On Unix it always does. On
/// Windows the backslash is a path separator, so it only escapes characters
/// that are special to the shell.
fn backslash_escapes(next: char) -> bool {
    if !cfg!(windows) {
        return true;
    }
    matches!(
        next,
        ' ' | '\t'
            | '"'
            | '\''
            | '$'
            | '`'
            | '|'
            | '&'
            | ';'
            | '<'
            | '>'
            | '('
            | ')'
            | '*'
            | '?'
            | '['
            | ']'
            | '#'
    )
}
