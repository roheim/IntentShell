//! Patterns with `*`, `?`, `[...]` and groups such as `@(a|b)`, for file names,
//! `match` and `${x%pat}`.
//!
//! In a pattern string a backslash makes the next character ordinary.

/// A compiled pattern. `*` matches any characters, also `/`. A `[` that is
/// never closed is an ordinary character.
pub struct Pattern {
    toks: Vec<Tok>,
    ignore_case: bool,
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
    /// `@(a|b)`, `?( )`, `*( )`, `+( )` or `!( )`, by the character before it.
    Group {
        kind: char,
        choices: Vec<Vec<Tok>>,
    },
}

/// Does a group of patterns, such as `@(a|b)`, start with these two characters?
pub fn opens_group(c: char, next: Option<char>) -> bool {
    next == Some('(') && matches!(c, '@' | '?' | '*' | '+' | '!')
}

/// Is there a character in `text` that makes it a pattern?
pub fn is_pattern(text: &str) -> bool {
    text.contains(['*', '?'])
        || (text.contains('[') && text.contains(']'))
        || ["@(", "+(", "!("].iter().any(|g| text.contains(g))
}

impl Tok {
    fn matches(&self, c: char) -> bool {
        match self {
            Tok::Star | Tok::Any => true,
            Tok::Char(p) => *p == c,
            Tok::Group { .. } => false,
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

    /// The same with `A` as good as `a`.
    fn matches_any_case(&self, c: char) -> bool {
        let both = |test: &dyn Fn(char) -> bool| {
            test(c) || c.to_lowercase().any(test) || c.to_uppercase().any(test)
        };
        match self {
            Tok::Class {
                negated: true,
                ranges,
                named,
            } => {
                let listed = Tok::Class {
                    negated: false,
                    ranges: ranges.clone(),
                    named: named.clone(),
                };
                !both(&|c| listed.matches(c))
            }
            tok => both(&|c| tok.matches(c)),
        }
    }
}

/// The tokens for a text read backwards.
fn reversed(toks: &[Tok]) -> Vec<Tok> {
    let turn = |t: &Tok| match t {
        Tok::Group { kind, choices } => Tok::Group {
            kind: *kind,
            choices: choices.iter().map(|c| reversed(c)).collect(),
        },
        t => t.clone(),
    };
    toks.iter().rev().map(turn).collect()
}

/// Make every character of `text` ordinary, also between brackets.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '*' | '?' | '[' | ']' | '!' | '^' | '-' | '\\' | '(' | ')' | '|'
        ) {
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
        Pattern {
            toks: parse_sequence(&p, false).0,
            ignore_case: false,
        }
    }

    /// Is it about names that start with a dot, as in `.*` or `@(.a|b)`?
    pub fn wants_hidden(&self) -> bool {
        fn wants(toks: &[Tok]) -> bool {
            match toks.first() {
                Some(Tok::Char(c)) => *c == '.',
                Some(Tok::Group { kind, choices }) => {
                    *kind != '!' && choices.iter().any(|c| wants(c))
                }
                _ => false,
            }
        }
        wants(&self.toks)
    }

    /// Take `A` and `a` for the same if `yes`, as after `shopt -s nocasematch`.
    pub fn ignoring_case(mut self, yes: bool) -> Pattern {
        self.ignore_case = yes;
        self
    }

    fn fits(&self, tok: &Tok, c: char) -> bool {
        if self.ignore_case {
            tok.matches_any_case(c)
        } else {
            tok.matches(c)
        }
    }

    fn reversed(&self) -> Pattern {
        Pattern {
            toks: reversed(&self.toks),
            ignore_case: self.ignore_case,
        }
    }

    /// Where a match of `toks` in `t` can end if it starts at one of `starts`.
    /// Both have one entry for each place between two characters.
    fn ends(&self, toks: &[Tok], t: &[char], starts: Vec<bool>) -> Vec<bool> {
        let mut at = starts;
        for tok in toks {
            let mut next = vec![false; at.len()];
            match tok {
                Tok::Star => {
                    let first = at.iter().position(|on| *on).unwrap_or(at.len());
                    next[first..].fill(true);
                }
                Tok::Group { kind, choices } => next = self.group_ends(*kind, choices, t, &at),
                tok => {
                    for (i, c) in t.iter().enumerate() {
                        next[i + 1] = at[i] && self.fits(tok, *c);
                    }
                }
            }
            at = next;
        }
        at
    }

    fn group_ends(&self, kind: char, choices: &[Vec<Tok>], t: &[char], at: &[bool]) -> Vec<bool> {
        let once = |starts: &[bool]| {
            let mut ends = vec![false; starts.len()];
            for choice in choices {
                for (i, on) in self.ends(choice, t, starts.to_vec()).iter().enumerate() {
                    ends[i] |= on;
                }
            }
            ends
        };
        match kind {
            '!' => {
                // Every stretch that none of the choices matches as a whole.
                let mut ends = vec![false; at.len()];
                for from in (0..at.len()).filter(|i| at[*i]) {
                    let mut start = vec![false; at.len()];
                    start[from] = true;
                    let taken = once(&start);
                    for to in from..at.len() {
                        ends[to] |= !taken[to];
                    }
                }
                ends
            }
            '*' | '+' => {
                let mut ends = if kind == '*' { at.to_vec() } else { once(at) };
                loop {
                    let more = once(&ends);
                    let before = ends.clone();
                    ends.iter_mut().zip(more).for_each(|(e, m)| *e |= m);
                    if ends == before {
                        return ends;
                    }
                }
            }
            _ => {
                let mut ends = once(at);
                if kind == '?' {
                    ends.iter_mut().zip(at).for_each(|(e, a)| *e |= a);
                }
                ends
            }
        }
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
        if self.toks.iter().any(|t| matches!(t, Tok::Group { .. })) {
            let mut start = vec![false; t.len() + 1];
            start[0] = true;
            let ends = self.ends(&self.toks, t, start);
            return if longest {
                ends.iter().rposition(|on| *on)
            } else {
                ends.iter().position(|on| *on)
            };
        }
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
                if on[i] && self.fits(&self.toks[i], c) {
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
        let rev = self.reversed();
        let cut = rev.prefix(&t, longest).unwrap_or(0);
        t[cut..].iter().rev().collect()
    }

    /// `${text/#pattern/with}`, or `${text/%pattern/with}` with `at_end`.
    pub fn replace_at(&self, text: &str, with: &str, at_end: bool) -> String {
        let mut t: Vec<char> = text.chars().collect();
        let found = if at_end {
            t.reverse();
            let rev = self.reversed();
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

/// The tokens of `p`, and how much of it they take. In a group they end at its
/// next `|` or `)`.
fn parse_sequence(p: &[(char, bool)], in_group: bool) -> (Vec<Tok>, usize) {
    let mut toks = Vec::new();
    let mut i = 0;
    while i < p.len() {
        if in_group && matches!(p[i], ('|' | ')', true)) {
            break;
        }
        if let Some((group, len)) = parse_group(&p[i..]) {
            toks.push(group);
            i += len;
            continue;
        }
        let (tok, len) = match p[i] {
            ('*', true) => (Tok::Star, 1),
            ('?', true) => (Tok::Any, 1),
            ('[', true) => parse_class(&p[i..]).unwrap_or((Tok::Char('['), 1)),
            (c, _) => (Tok::Char(c), 1),
        };
        toks.push(tok);
        i += len;
    }
    (toks, i)
}

/// The group that `p` starts with, or `None` if there is none that is closed.
fn parse_group(p: &[(char, bool)]) -> Option<(Tok, usize)> {
    let (&(kind, special), &(open, opens)) = (p.first()?, p.get(1)?);
    if !special || !opens || !opens_group(kind, Some(open)) {
        return None;
    }
    let mut choices = Vec::new();
    let mut i = 2;
    loop {
        let (choice, len) = parse_sequence(&p[i..], true);
        choices.push(choice);
        i += len + 1;
        if p.get(i - 1)?.0 == ')' {
            return Some((Tok::Group { kind, choices }, i));
        }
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
