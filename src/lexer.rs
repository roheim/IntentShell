use crate::ast::{Word, WordPart};

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Word(Word),
    Pipe,        // |
    AndAnd,      // &&
    OrOr,        // ||
    Amp,         // &
    Semi,        // ;
    Newline,     // \n
    LParen,      // (
    RParen,      // )
    Gt,          // >
    GtGt,        // >>
    Lt,          // <
    TwoGt,       // 2>
    TwoGtGt,     // 2>>
    TwoGtAmpOne, // 2>&1
    GtAmpTwo,    // >&2
    AmpGt,       // &>
    AmpGtGt,     // &>>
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
}

impl std::fmt::Display for LexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LexError::UnclosedSingleQuote => write!(f, "unclosed single quote"),
            LexError::UnclosedDoubleQuote => write!(f, "unclosed double quote"),
            LexError::UnclosedBrace => write!(f, "unclosed '${{' expansion"),
            LexError::UnclosedCmdSubst => write!(f, "unclosed '$(' command substitution"),
            LexError::TrailingBackslash => write!(f, "trailing backslash"),
        }
    }
}

pub fn tokenize(input: &str) -> Result<Vec<SpannedToken>, LexError> {
    let chars: Vec<char> = input.chars().collect();
    let byte_offsets: Vec<usize> = input
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(input.len()))
        .collect();
    let mut i = 0;
    let mut tokens = Vec::new();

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
        if c == '>' {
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
        if c == '<' {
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

        // Word
        let word = lex_word(&chars, &mut i)?;
        tokens.push(SpannedToken {
            token: Token::Word(word),
            start,
            end: byte_offsets[i],
        });
    }

    Ok(tokens)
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

fn lex_word(chars: &[char], i: &mut usize) -> Result<Word, LexError> {
    let mut parts: Vec<WordPart> = Vec::new();
    let mut lit = String::new();

    let flush = |lit: &mut String, parts: &mut Vec<WordPart>| {
        if !lit.is_empty() {
            parts.push(WordPart::Literal(std::mem::take(lit)));
        }
    };

    while *i < chars.len() {
        let c = chars[*i];
        if is_delimiter(c) {
            break;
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
                if !backslash_escapes(next) {
                    // Windows path separator, e.g. C:\Users\me
                    lit.push('\\');
                    *i += 1;
                    continue;
                }
                lit.push(next);
                *i += 2;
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
            '$' => {
                if let Some(var_part) = lex_dollar(chars, i)? {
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

fn lex_double_quoted(chars: &[char], i: &mut usize) -> Result<Vec<WordPart>, LexError> {
    *i += 1; // skip opening "
    let mut parts = Vec::new();
    let mut lit = String::new();

    let flush = |lit: &mut String, parts: &mut Vec<WordPart>| {
        if !lit.is_empty() {
            parts.push(WordPart::Literal(std::mem::take(lit)));
        }
    };

    while *i < chars.len() {
        let c = chars[*i];
        if c == '"' {
            *i += 1;
            flush(&mut lit, &mut parts);
            return Ok(parts);
        }
        if c == '\\' && *i + 1 < chars.len() {
            let next = chars[*i + 1];
            match next {
                '"' | '$' | '`' => {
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
            if let Some(var_part) = lex_dollar(chars, i)? {
                flush(&mut lit, &mut parts);
                parts.push(var_part);
                continue;
            }
        }
        lit.push(c);
        *i += 1;
    }

    Err(LexError::UnclosedDoubleQuote)
}

fn lex_dollar(chars: &[char], i: &mut usize) -> Result<Option<WordPart>, LexError> {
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
        while *i < chars.len() {
            let c = chars[*i];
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

    // Braced variable ${VAR} or ${VAR:-default}
    if next == '{' {
        *i += 2;
        let mut inner = String::new();
        let mut closed = false;
        while *i < chars.len() {
            if chars[*i] == '}' {
                *i += 1;
                closed = true;
                break;
            }
            inner.push(chars[*i]);
            *i += 1;
        }
        if !closed {
            return Err(LexError::UnclosedBrace);
        }
        if let Some((name, def)) = inner.split_once(":-") {
            return Ok(Some(WordPart::VarDefault(
                name.to_string(),
                def.to_string(),
            )));
        }
        return Ok(Some(WordPart::Var(inner)));
    }

    // Special vars
    if matches!(next, '?' | '$' | '#' | '@' | '*') || next.is_ascii_digit() {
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
            | LexError::TrailingBackslash,
        ) => true,
        Ok(tokens) => {
            if let Some(last) = tokens.last() {
                if matches!(last.token, Token::Pipe | Token::AndAnd | Token::OrOr) {
                    return true;
                }
            }
            // Check unbalanced control-flow blocks (if/for/while/fn vs end)
            let mut depth: isize = 0;
            let mut at_stmt_start = true;
            for st in &tokens {
                match &st.token {
                    Token::Semi
                    | Token::Newline
                    | Token::AndAnd
                    | Token::OrOr
                    | Token::Pipe
                    | Token::RParen => {
                        at_stmt_start = true;
                    }
                    Token::Word(w) => {
                        if let Some(s) = w.as_literal() {
                            if at_stmt_start && matches!(s.as_str(), "if" | "for" | "while" | "fn")
                            {
                                depth += 1;
                                at_stmt_start = false;
                            } else if depth > 0 && matches!(s.as_str(), "end" | "fi" | "done") {
                                depth -= 1;
                                at_stmt_start = true;
                            } else {
                                at_stmt_start = matches!(s.as_str(), "then" | "do" | "else");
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
