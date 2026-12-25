//! `set -H`: `!!`, `!git`, `!$`, `^old^new^` and the like stand for commands of
//! the history, or for parts of them.

/// What a line turned into.
#[derive(Debug, PartialEq)]
pub struct Expanded {
    pub text: String,
    /// `:p`: show it, but do not run it.
    pub only_print: bool,
}

/// Characters that end the `git` of `!git`.
const ENDS: &str = " \t\n:;&()|<>\"'";

/// Replace the references to `history` in `line`, whose last command comes
/// last. `None` if there are none, and a message if one of them has no match.
pub fn expand(line: &str, history: &[&str]) -> Result<Option<Expanded>, String> {
    let quick;
    let line = match line.strip_prefix('^') {
        // `^old^new^` is short for `!!:s^old^new^`.
        Some(rest) if rest.contains('^') => {
            quick = format!("!!:s^{rest}");
            quick.as_str()
        }
        _ => line,
    };
    let text: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut quote = None;
    let (mut found, mut only_print) = (false, false);
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        match (quote, c) {
            (Some('\''), '\'') => quote = None,
            (Some('\''), _) => {}
            (_, '\\') => {
                out.push(c);
                out.extend(text.get(i + 1));
                i += 2;
                continue;
            }
            (Some('"'), '"') => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            // A comment is left alone.
            (None, '#') if i == 0 || text[i - 1].is_whitespace() => {
                out.extend(&text[i..]);
                break;
            }
            (_, '!') if refers(&text, i, quote) => {
                let mut at = i + 1;
                let part = reference(&text, &mut at, history, &out)?;
                out.push_str(&part.text);
                only_print |= part.only_print;
                found = true;
                i = at;
                continue;
            }
            _ => {}
        }
        out.push(c);
        i += 1;
    }
    let text = out;
    Ok(found.then_some(Expanded { text, only_print }))
}

/// Is the `!` at `i` more than a character? Not in `a != b`, `!(x)`, `[!a]`,
/// `$!` and `${!x}`, nor in front of white space.
fn refers(text: &[char], i: usize, quote: Option<char>) -> bool {
    let before = i.checked_sub(1).map(|b| text[b]);
    let Some(next) = text.get(i + 1) else {
        return false;
    };
    let ends = next.is_whitespace() || matches!(next, '=' | '(') || quote == Some(*next);
    !ends && !matches!(before, Some('[' | '$' | '{'))
}

/// The reference after the `!` in front of `at`.
fn reference(
    text: &[char],
    at: &mut usize,
    history: &[&str],
    so_far: &str,
) -> Result<Expanded, String> {
    let from = *at;
    let peek = |at: usize| text.get(at).copied();
    let take = |at: &mut usize, wanted: &dyn Fn(char) -> bool| {
        let start = *at;
        while text.get(*at).is_some_and(|c| wanted(*c)) {
            *at += 1;
        }
        text[start..*at].iter().collect::<String>()
    };
    let last = || history.last().map(|h| h.to_string());
    let mut searched = None;
    let event = match peek(*at) {
        Some('!') => {
            *at += 1;
            last()
        }
        // `!$` is short for `!!:$`.
        Some(':' | '$' | '^' | '*') => last(),
        Some('%') => last(),
        Some('#') => {
            *at += 1;
            Some(so_far.to_string())
        }
        Some('?') => {
            *at += 1;
            let part = take(at, &|c| c != '?' && c != '\n');
            if peek(*at) == Some('?') {
                *at += 1;
            }
            let hit = history.iter().rev().find(|h| h.contains(&part));
            searched = Some(part);
            hit.map(|h| h.to_string())
        }
        Some(c)
            if c.is_ascii_digit()
                || (c == '-' && peek(*at + 1).is_some_and(|c| c.is_ascii_digit())) =>
        {
            let back = c == '-';
            *at += usize::from(back);
            let number: usize = take(at, &|c| c.is_ascii_digit()).parse().unwrap_or(0);
            let index = match back {
                true => history.len().checked_sub(number.max(1)),
                false => number.checked_sub(1),
            };
            index.and_then(|i| history.get(i)).map(|h| h.to_string())
        }
        _ => {
            let start = take(at, &|c| !ENDS.contains(c));
            let hit = history.iter().rev().find(|h| h.starts_with(&start));
            hit.filter(|_| !start.is_empty()).map(|h| h.to_string())
        }
    };
    let name = |to: usize| format!("!{}", text[from..to].iter().collect::<String>());
    let event = event.ok_or_else(|| format!("{}: event not found", name(*at)))?;
    // Which words of it.
    let colon = peek(*at) == Some(':');
    let next = peek(*at + usize::from(colon));
    let chooses = match next {
        Some('$' | '^' | '*' | '%' | '-') => true,
        Some(c) => colon && c.is_ascii_digit(),
        None => false,
    };
    let mut result = event;
    if chooses {
        *at += usize::from(colon);
        let words = words(&result);
        let last = words.len().saturating_sub(1);
        let one = |at: &mut usize| -> Option<usize> {
            match peek(*at) {
                Some('^') => {
                    *at += 1;
                    Some(1)
                }
                Some('$') => {
                    *at += 1;
                    Some(last)
                }
                Some('%') => {
                    *at += 1;
                    let part = searched.as_deref()?;
                    words.iter().position(|w| w.contains(part))
                }
                Some(c) if c.is_ascii_digit() => take(at, &|c| c.is_ascii_digit()).parse().ok(),
                _ => None,
            }
        };
        let bad = |at: usize| format!("{}: bad word specifier", name(at));
        let range = if peek(*at) == Some('*') {
            *at += 1;
            (1, last)
        } else {
            let first = match peek(*at) {
                Some('-') => 0,
                _ => one(at).ok_or_else(|| bad(*at))?,
            };
            match peek(*at) {
                Some('*') => {
                    *at += 1;
                    (first, last)
                }
                Some('-') => {
                    *at += 1;
                    // `x-` leaves out the last word.
                    let end = one(at).unwrap_or(last.saturating_sub(1));
                    (first, end)
                }
                _ => (first, first),
            }
        };
        let all = peek(*at - 1) == Some('*');
        result = match words.get(range.0..(range.1 + 1).max(range.0)) {
            Some(chosen) if range.1 >= range.0 => chosen.join(" "),
            _ if all => String::new(),
            _ => return Err(bad(*at)),
        };
    }
    let mut only_print = false;
    while peek(*at) == Some(':') {
        let start = *at;
        *at += 1;
        let mut everywhere = false;
        let mut each_word = false;
        while let Some(c @ ('g' | 'a' | 'G')) = peek(*at) {
            everywhere |= c != 'G';
            each_word |= c == 'G';
            *at += 1;
        }
        let Some(c) = peek(*at) else {
            *at = start;
            break;
        };
        *at += 1;
        let cut_at = |text: &str, i: Option<usize>, after: bool| match (i, after) {
            (Some(i), false) => text[..i].to_string(),
            (Some(i), true) => text[i..].to_string(),
            (None, _) => text.to_string(),
        };
        result = match c {
            'h' => cut_at(&result, result.rfind('/'), false),
            't' => cut_at(&result, result.rfind('/').map(|i| i + 1), true),
            'r' => cut_at(&result, result.rfind('.'), false),
            'e' => cut_at(&result, result.rfind('.'), true),
            'p' => {
                only_print = true;
                result
            }
            'q' => format!("'{}'", result.replace('\'', "'\\''")),
            'x' => words(&result)
                .iter()
                .map(|w| format!("'{}'", w.replace('\'', "'\\''")))
                .collect::<Vec<_>>()
                .join(" "),
            's' => {
                let Some(mark) = peek(*at) else {
                    return Err(format!("{}: substitution failed", name(*at)));
                };
                *at += 1;
                let part = |at: &mut usize| {
                    let mut out = String::new();
                    while let Some(c) = peek(*at) {
                        *at += 1;
                        match c {
                            c if c == mark => break,
                            '\\' if peek(*at) == Some(mark) => {
                                out.push(mark);
                                *at += 1;
                            }
                            c => out.push(c),
                        }
                    }
                    out
                };
                let old = part(at);
                let new = part(at).replace("\\&", "\u{0}");
                let new = new.replace('&', &old).replace('\u{0}', "&");
                if old.is_empty() || !result.contains(&old) {
                    let shown = name(*at);
                    return Err(format!("{shown}: substitution failed"));
                }
                match (everywhere, each_word) {
                    (true, _) => result.replace(&old, &new),
                    (_, true) => words(&result)
                        .iter()
                        .map(|w| w.replacen(&old, &new, 1))
                        .collect::<Vec<_>>()
                        .join(" "),
                    _ => result.replacen(&old, &new, 1),
                }
            }
            _ => return Err(format!(":{c}: unrecognized history modifier")),
        };
    }
    Ok(Expanded {
        text: result,
        only_print,
    })
}

/// The words of a command, with their quotes. Operators are words too.
pub fn words(command: &str) -> Vec<String> {
    let text: Vec<char> = command.chars().collect();
    let mut words = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text[i].is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let operator = |c: char| matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')');
        // The number in `2>file` belongs to the operator.
        let digits = text[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if matches!(text.get(i + digits), Some('<' | '>')) {
            i += digits;
        }
        if operator(text[i]) {
            let first = text[i];
            i += 1;
            if !matches!(first, '(' | ')') {
                while text.get(i).is_some_and(|c| {
                    *c == first
                        || (*c == '&' && matches!(first, '<' | '>'))
                        || (first == '&' && *c == '>')
                }) {
                    i += 1;
                }
            }
            // `>&1` and `>&-` are one word.
            if text[i - 1] == '&' && matches!(first, '<' | '>') {
                while text.get(i).is_some_and(|c| c.is_ascii_digit() || *c == '-') {
                    i += 1;
                }
            }
        } else {
            let mut quote = None;
            while let Some(c) = text.get(i) {
                match (quote, *c) {
                    (None | Some('"'), '\\') => i += 1,
                    (None, '"' | '\'' | '`') => quote = Some(*c),
                    (Some(q), c) if q == c => quote = None,
                    (None, c) if c.is_whitespace() || operator(c) => break,
                    _ => {}
                }
                i += 1;
            }
        }
        i = i.min(text.len());
        words.push(text[start..i].iter().collect());
    }
    words
}
