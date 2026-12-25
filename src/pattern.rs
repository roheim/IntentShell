//! Patterns with `*`, `?` and `[...]`, for file names, `match` and `${x%pat}`.
//!
//! In a pattern string a backslash makes the next character ordinary.

/// A compiled pattern. `*` matches any characters, also `/`. A `[` that is
/// never closed is an ordinary character.
pub struct Pattern {
    toks: Vec<Tok>,
}

type CharTest = fn(char) -> bool;

#[derive(Clone)]
enum Tok {
    Star,
    Any,
    Char(char),
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
        /// `[:digit:]` and the like.
        named: Vec<CharTest>,
    },
}

impl Tok {
    fn matches(&self, c: char) -> bool {
        match self {
            Tok::Star | Tok::Any => true,
            Tok::Char(p) => *p == c,
            Tok::Class {
                negated,
                ranges,
                named,
            } => {
                let listed = ranges.iter().any(|(lo, hi)| (*lo..=*hi).contains(&c));
                (listed || named.iter().any(|is| is(c))) != *negated
            }
        }
    }
}

/// Make every character of `text` ordinary, also between brackets.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '!' | '^' | '-' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl Pattern {
    pub fn new(pattern: &str) -> Pattern {
        // Each character, and whether it can be special.
        let mut p: Vec<(char, bool)> = Vec::new();
        let mut chars = pattern.chars();
        while let Some(c) = chars.next() {
            p.push(match c {
                '\\' => (chars.next().unwrap_or(c), false),
                _ => (c, true),
            });
        }
        let mut toks = Vec::new();
        let mut i = 0;
        while i < p.len() {
            let (tok, len) = match p[i] {
                ('*', true) => (Tok::Star, 1),
                ('?', true) => (Tok::Any, 1),
                ('[', true) => parse_class(&p[i..]).unwrap_or((Tok::Char('['), 1)),
                (c, _) => (Tok::Char(c), 1),
            };
            toks.push(tok);
            i += len;
        }
        Pattern { toks }
    }

    /// The text this pattern stands for, if nothing in it is special.
    pub fn literal(&self) -> Option<String> {
        self.toks
            .iter()
            .map(|t| match t {
                Tok::Char(c) => Some(*c),
                _ => None,
            })
            .collect()
    }

    pub fn matches(&self, text: &str) -> bool {
        let t: Vec<char> = text.chars().collect();
        self.prefix(&t, true) == Some(t.len())
    }

    /// Length of the shortest or longest start of `t` that matches.
    fn prefix(&self, t: &[char], longest: bool) -> Option<usize> {
        let n = self.toks.len();
        // on[i]: the first i tokens match the text read so far.
        let mut on = vec![false; n + 1];
        on[0] = true;
        let mut best = None;
        for pos in 0..=t.len() {
            for i in 0..n {
                on[i + 1] |= on[i] && matches!(self.toks[i], Tok::Star);
            }
            if on[n] {
                best = Some(pos);
                if !longest {
                    break;
                }
            }
            let Some(&c) = t.get(pos) else { break };
            let mut next = vec![false; n + 1];
            for i in 0..n {
                if on[i] && self.toks[i].matches(c) {
                    let stay = matches!(self.toks[i], Tok::Star);
                    next[if stay { i } else { i + 1 }] = true;
                }
            }
            if !next.contains(&true) {
                break;
            }
            on = next;
        }
        best
    }

    /// `${text#pattern}`, or `${text##pattern}` with `longest`.
    pub fn trim_start(&self, text: &str, longest: bool) -> String {
        let t: Vec<char> = text.chars().collect();
        t[self.prefix(&t, longest).unwrap_or(0)..].iter().collect()
    }

    /// `${text%pattern}`, or `${text%%pattern}` with `longest`.
    pub fn trim_end(&self, text: &str, longest: bool) -> String {
        // An end of the text matches when it does so read backwards.
        let t: Vec<char> = text.chars().rev().collect();
        let rev = Pattern {
            toks: self.toks.iter().rev().cloned().collect(),
        };
        let cut = rev.prefix(&t, longest).unwrap_or(0);
        t[cut..].iter().rev().collect()
    }

    /// `${text/#pattern/with}`, or `${text/%pattern/with}` with `at_end`.
    pub fn replace_at(&self, text: &str, with: &str, at_end: bool) -> String {
        let mut t: Vec<char> = text.chars().collect();
        let found = if at_end {
            t.reverse();
            let rev = Pattern {
                toks: self.toks.iter().rev().cloned().collect(),
            };
            let found = rev.prefix(&t, true).map(|n| t.len() - n);
            t.reverse();
            found.map(|at| (at, t.len()))
        } else {
            self.prefix(&t, true).map(|n| (0, n))
        };
        match found {
            Some((from, to)) => {
                let (before, after) = (t[..from].iter(), t[to..].iter());
                before
                    .copied()
                    .chain(with.chars())
                    .chain(after.copied())
                    .collect()
            }
            None => text.to_string(),
        }
    }

    /// Replace the first or all of the longest matches.
    pub fn replace(&self, text: &str, with: &str, all: bool) -> String {
        let t: Vec<char> = text.chars().collect();
        if t.is_empty() && !self.toks.is_empty() && self.matches("") {
            return with.to_string();
        }
        let mut out = String::new();
        let mut i = 0;
        while i < t.len() {
            match self.prefix(&t[i..], true) {
                Some(len) if len > 0 => {
                    out.push_str(with);
                    i += len;
                    if !all {
                        break;
                    }
                }
                _ => {
                    out.push(t[i]);
                    i += 1;
                }
            }
        }
        out.extend(&t[i..]);
        out
    }
}

/// The class `[:NAME:]` that `p` starts with, and its length.
fn parse_named(p: &[(char, bool)]) -> Option<(CharTest, usize)> {
    if !p.starts_with(&[('[', true), (':', true)]) {
        return None;
    }
    let len = p[2..].iter().position(|(c, _)| *c == ':')?;
    if p.get(len + 3) != Some(&(']', true)) {
        return None;
    }
    let name: String = p[2..len + 2].iter().map(|(c, _)| c).collect();
    Some((crate::regex::named_class(&name).ok()?, len + 4))
}

/// Parse the `[...]` that `p` starts with, or `None` if it is never closed.
fn parse_class(p: &[(char, bool)]) -> Option<(Tok, usize)> {
    let negated = matches!(p.get(1), Some(('!' | '^', true)));
    let mut i = if negated { 2 } else { 1 };
    let first = i;
    let mut ranges = Vec::new();
    let mut named = Vec::new();
    loop {
        let &(lo, _) = p.get(i)?;
        if p[i] == (']', true) && i > first {
            let class = Tok::Class {
                negated,
                ranges,
                named,
            };
            return Some((class, i + 1));
        }
        if let Some((is, len)) = parse_named(&p[i..]) {
            named.push(is);
            i += len;
            continue;
        }
        match (p.get(i + 1), p.get(i + 2)) {
            (Some(('-', true)), Some(end)) if *end != (']', true) => {
                ranges.push((lo, end.0));
                i += 3;
            }
            _ => {
                ranges.push((lo, lo));
                i += 1;
            }
        }
    }
}
