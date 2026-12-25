//! Brace expansion: `a{b,c}d` and `{1..5}` become several words before
//! anything else is expanded. Braces that are quoted, escaped, or hold no list
//! or range stay as they are, so `find -exec rm {} \;` still works.

use crate::ast::{Word, WordPart};

/// More words than this from one range are not worth making.
const LIMIT: i64 = 100_000;

/// A word taken apart into unquoted characters and everything else.
#[derive(Clone)]
enum Unit {
    Char(char),
    Part(WordPart),
}

/// The words that `word` stands for, or `None` if it has no braces to expand.
pub fn expand(word: &Word) -> Option<Vec<Word>> {
    let has_brace = word
        .parts
        .iter()
        .any(|p| matches!(p, WordPart::Literal(s) if s.contains('{')));
    if !has_brace {
        return None;
    }
    let mut units = Vec::new();
    for part in &word.parts {
        match part {
            WordPart::Literal(s) => units.extend(s.chars().map(Unit::Char)),
            p => units.push(Unit::Part(p.clone())),
        }
    }
    let words = split(&units)?;
    Some(words.into_iter().map(join).collect())
}

fn join(units: Vec<Unit>) -> Word {
    let mut parts = Vec::new();
    let mut text = String::new();
    for unit in units {
        match unit {
            Unit::Char(c) => text.push(c),
            Unit::Part(p) => {
                if !text.is_empty() {
                    parts.push(WordPart::Literal(std::mem::take(&mut text)));
                }
                parts.push(p);
            }
        }
    }
    if !text.is_empty() {
        parts.push(WordPart::Literal(text));
    }
    Word { parts }
}

/// Expand the first brace expression and, in each result, the ones after it.
fn split(units: &[Unit]) -> Option<Vec<Vec<Unit>>> {
    for open in 0..units.len() {
        if !matches!(units[open], Unit::Char('{')) {
            continue;
        }
        let mut depth = 0usize;
        let mut commas = Vec::new();
        for close in open + 1..units.len() {
            match units[close] {
                Unit::Char('{') => depth += 1,
                Unit::Char('}') if depth > 0 => depth -= 1,
                Unit::Char(',') if depth == 0 => commas.push(close),
                Unit::Char('}') => {
                    let choices = if commas.is_empty() {
                        range(&units[open + 1..close])
                    } else {
                        let mut from = open + 1;
                        let mut choices = Vec::new();
                        for &at in commas.iter().chain([&close]) {
                            choices.push(units[from..at].to_vec());
                            from = at + 1;
                        }
                        Some(choices)
                    };
                    let Some(choices) = choices else { break };
                    let mut out = Vec::new();
                    for choice in choices {
                        let mut next = units[..open].to_vec();
                        next.extend(choice);
                        next.extend_from_slice(&units[close + 1..]);
                        match split(&next) {
                            Some(words) => out.extend(words),
                            None => out.push(next),
                        }
                        if out.len() as i64 > LIMIT {
                            return None;
                        }
                    }
                    return Some(out);
                }
                _ => {}
            }
        }
    }
    None
}

/// `1..5`, `5..1`, `01..10`, `a..e`, each with an optional `..STEP`.
fn range(inner: &[Unit]) -> Option<Vec<Vec<Unit>>> {
    let text: String = inner
        .iter()
        .map(|u| match u {
            Unit::Char(c) => Some(*c),
            Unit::Part(_) => None,
        })
        .collect::<Option<_>>()?;
    let pieces: Vec<&str> = text.split("..").collect();
    let (from, to, step) = match pieces.as_slice() {
        [a, b] => (*a, *b, 1),
        [a, b, s] => (*a, *b, s.parse::<i64>().ok()?.checked_abs()?.max(1)),
        _ => return None,
    };
    let letter = |s: &str| {
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphabetic() => Some(c as i64),
            _ => None,
        }
    };
    let (start, end, letters) = match (from.parse::<i64>(), to.parse::<i64>()) {
        (Ok(a), Ok(b)) => (a, b, false),
        _ => (letter(from)?, letter(to)?, true),
    };
    if end.checked_sub(start)?.checked_abs()? / step >= LIMIT {
        return None;
    }
    // A leading zero asks for numbers of equal width.
    let zero = |s: &str| {
        let digits = s.trim_start_matches('-');
        digits.len() > 1 && digits.starts_with('0')
    };
    let width = if zero(from) || zero(to) {
        from.len().max(to.len())
    } else {
        0
    };
    let step = if start <= end { step } else { -step };
    let mut out = Vec::new();
    let mut n = start;
    while if step > 0 { n <= end } else { n >= end } {
        let text = if letters {
            ((n as u8) as char).to_string()
        } else {
            format!("{n:0width$}")
        };
        out.push(text.chars().map(Unit::Char).collect());
        n = n.checked_add(step)?;
    }
    Some(out)
}
