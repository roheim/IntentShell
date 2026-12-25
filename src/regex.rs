//! Regular expressions for `=~`: the extended ones of POSIX, matched by
//! backtracking. `.`, `[...]`, `^`, `$`, `( )`, `|`, `*`, `+`, `?` and
//! `{m,n}`, each of which takes as much as it can. Of the additions of GNU there
//! are `\1` for the text of a group, `\w`, `\s`, `\d` with their opposites in
//! capitals, `\b`, `\B`, `\<` and `\>`.

/// How many steps a match may take before it is given up.
const STEPS: usize = 2_000_000;

enum Node {
    Char(char),
    Any,
    Class {
        negated: bool,
        items: Vec<Item>,
    },
    Start,
    End,
    /// The same text as that group.
    Again(usize),
    /// The edge of a word: `\b`, or not one (`\B`), or only a start or an end.
    Edge(char),
    /// A group with its number and its alternatives.
    Group(usize, Vec<Vec<Node>>),
    Repeat(Box<Node>, usize, Option<usize>),
}

impl Node {
    /// Does this part, which stands for one character, match `c`?
    /// With `any_case`, `A` is as good as `a`.
    fn takes(&self, c: char, any_case: bool) -> bool {
        let either = |test: &dyn Fn(char) -> bool| {
            test(c) || any_case && (c.to_lowercase().any(test) || c.to_uppercase().any(test))
        };
        match self {
            Node::Char(own) => either(&|c| *own == c),
            Node::Any => true,
            Node::Class { negated, items } => {
                let inside = items.iter().any(|item| match item {
                    Item::Range(a, b) => either(&|c| (*a..=*b).contains(&c)),
                    Item::Named(f) => either(&|c| f(c)),
                });
                inside != *negated
            }
            _ => false,
        }
    }
}

enum Item {
    Range(char, char),
    Named(fn(char) -> bool),
}

pub struct Regex {
    alternatives: Vec<Vec<Node>>,
    groups: usize,
    any_case: bool,
}

/// Where each group matched, the whole match first.
type Spans = Vec<Option<(usize, usize)>>;

impl Regex {
    pub fn new(pattern: &str) -> Result<Regex, String> {
        let mut p = Compiler {
            chars: pattern.chars().collect(),
            at: 0,
            groups: 0,
        };
        let alternatives = p.alternatives()?;
        if p.at < p.chars.len() {
            return Err("unmatched ')' in the regular expression".into());
        }
        Ok(Regex {
            alternatives,
            groups: p.groups,
            any_case: false,
        })
    }

    /// Take `A` and `a` for the same if `yes`.
    pub fn ignoring_case(mut self, yes: bool) -> Regex {
        self.any_case = yes;
        self
    }

    /// The text of the first match in `text` and of its groups, or `None`.
    pub fn captures(&self, text: &str) -> Result<Option<Vec<String>>, String> {
        let chars: Vec<char> = text.chars().collect();
        let mut m = Matcher {
            text: &chars,
            any_case: self.any_case,
            spans: vec![None; self.groups + 1],
            steps: 0,
        };
        for start in 0..=chars.len() {
            let mut end = 0;
            let found = m.any(&self.alternatives, start, &mut |_, at| {
                end = at;
                true
            });
            if m.steps > STEPS {
                return Err("the regular expression takes too long on this text".into());
            }
            if found {
                m.spans[0] = Some((start, end));
                let part = |span: &Option<(usize, usize)>| {
                    span.map_or(String::new(), |(a, b)| chars[a..b].iter().collect())
                };
                return Ok(Some(m.spans.iter().map(part).collect()));
            }
        }
        Ok(None)
    }
}

struct Compiler {
    chars: Vec<char>,
    at: usize,
    groups: usize,
}

impl Compiler {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        self.at += usize::from(c.is_some());
        c
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.at += usize::from(found);
        found
    }

    fn alternatives(&mut self) -> Result<Vec<Vec<Node>>, String> {
        let mut all = vec![self.sequence()?];
        while self.eat('|') {
            all.push(self.sequence()?);
        }
        Ok(all)
    }

    fn sequence(&mut self) -> Result<Vec<Node>, String> {
        let mut nodes: Vec<Node> = Vec::new();
        while let Some(c) = self.peek().filter(|c| !matches!(c, '|' | ')')) {
            self.at += 1;
            let node = match c {
                '.' => Node::Any,
                '^' => Node::Start,
                '$' => Node::End,
                '[' => self.class()?,
                '(' => {
                    self.groups += 1;
                    let number = self.groups;
                    let inner = self.alternatives()?;
                    if !self.eat(')') {
                        return Err("missing ')' in the regular expression".into());
                    }
                    Node::Group(number, inner)
                }
                '\\' => self.escape()?,
                '*' | '+' | '?' => return Err(format!("nothing to repeat before '{c}'")),
                c => Node::Char(c),
            };
            let node = self.repeated(node)?;
            nodes.push(node);
        }
        Ok(nodes)
    }

    /// What follows a backslash.
    fn escape(&mut self) -> Result<Node, String> {
        let c = self.next().ok_or("a regular expression ends in '\\'")?;
        let class = |f: fn(char) -> bool| Node::Class {
            negated: c.is_ascii_uppercase(),
            items: vec![Item::Named(f)],
        };
        Ok(match c {
            'w' | 'W' => class(is_word),
            's' | 'S' => class(char::is_whitespace),
            'd' | 'D' => class(|c| c.is_ascii_digit()),
            'b' | 'B' | '<' | '>' => Node::Edge(c),
            '1'..='9' => {
                let number = c as usize - '0' as usize;
                if number > self.groups {
                    return Err(format!("there is no group for '\\{c}'"));
                }
                Node::Again(number)
            }
            c => Node::Char(c),
        })
    }

    fn repeated(&mut self, mut node: Node) -> Result<Node, String> {
        loop {
            let (least, most) = match self.peek() {
                Some('*') => (0, None),
                Some('+') => (1, None),
                Some('?') => (0, Some(1)),
                Some('{')
                    if self
                        .chars
                        .get(self.at + 1)
                        .is_some_and(char::is_ascii_digit) =>
                {
                    self.at += 1;
                    let least = self.number()?;
                    let most = if self.eat(',') {
                        match self.peek() {
                            Some('}') => None,
                            _ => Some(self.number()?),
                        }
                    } else {
                        Some(least)
                    };
                    if self.peek() != Some('}') || most.is_some_and(|m| m < least) {
                        return Err("a bad '{m,n}' in the regular expression".into());
                    }
                    (least, most)
                }
                _ => return Ok(node),
            };
            self.at += 1;
            node = Node::Repeat(Box::new(node), least, most);
        }
    }

    fn number(&mut self) -> Result<usize, String> {
        let mut n = 0usize;
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            self.at += 1;
            n = n * 10 + d as usize;
            if n > 255 {
                return Err("a repeat count above 255".into());
            }
        }
        Ok(n)
    }

    fn class(&mut self) -> Result<Node, String> {
        let unclosed = "missing ']' in the regular expression";
        let negated = self.eat('^');
        let mut items = Vec::new();
        // A `]` that comes first is one of the characters.
        let mut first = true;
        loop {
            let c = self.next().ok_or(unclosed)?;
            if c == ']' && !first {
                return Ok(Node::Class { negated, items });
            }
            first = false;
            if c == '[' && self.eat(':') {
                let mut name = String::new();
                while let Some(d) = self.next().filter(|d| *d != ':') {
                    name.push(d);
                }
                if !self.eat(']') {
                    return Err(unclosed.into());
                }
                items.push(Item::Named(named_class(&name)?));
                continue;
            }
            let range = self.peek() == Some('-') && self.chars.get(self.at + 1) != Some(&']');
            if range {
                self.at += 1;
                items.push(Item::Range(c, self.next().ok_or(unclosed)?));
            } else {
                items.push(Item::Range(c, c));
            }
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The test for the characters of `[:NAME:]`.
pub(crate) fn named_class(name: &str) -> Result<fn(char) -> bool, String> {
    Ok(match name {
        "alpha" => |c| c.is_alphabetic(),
        "digit" => |c| c.is_ascii_digit(),
        "alnum" => |c| c.is_alphanumeric(),
        "space" => |c| c.is_whitespace(),
        "blank" => |c| c == ' ' || c == '\t',
        "upper" => |c| c.is_uppercase(),
        "lower" => |c| c.is_lowercase(),
        "punct" => |c| c.is_ascii_punctuation(),
        "xdigit" => |c| c.is_ascii_hexdigit(),
        "cntrl" => |c| c.is_control(),
        "print" => |c| !c.is_control(),
        "graph" => |c| !c.is_control() && !c.is_whitespace(),
        _ => return Err(format!("unknown class '[:{name}:]'")),
    })
}

/// What is left to match after the current part.
type Rest<'a> = dyn FnMut(&mut Matcher<'_>, usize) -> bool + 'a;

struct Matcher<'t> {
    any_case: bool,
    text: &'t [char],
    spans: Spans,
    steps: usize,
}

impl Matcher<'_> {
    fn any(&mut self, alternatives: &[Vec<Node>], at: usize, rest: &mut Rest) -> bool {
        alternatives.iter().any(|seq| self.sequence(seq, at, rest))
    }

    fn sequence(&mut self, nodes: &[Node], at: usize, rest: &mut Rest) -> bool {
        match nodes.split_first() {
            None => rest(self, at),
            Some((node, more)) => self.node(node, at, &mut |m, next| m.sequence(more, next, rest)),
        }
    }

    fn node(&mut self, node: &Node, at: usize, rest: &mut Rest) -> bool {
        self.steps += 1;
        if self.steps > STEPS {
            return false;
        }
        let here = self.text.get(at).copied();
        match node {
            Node::Char(_) | Node::Any | Node::Class { .. } => {
                here.is_some_and(|c| node.takes(c, self.any_case)) && rest(self, at + 1)
            }
            Node::Again(number) => match self.spans[*number] {
                Some((a, b)) => {
                    let end = at + b - a;
                    self.text.get(at..end) == Some(&self.text[a..b]) && rest(self, end)
                }
                None => false,
            },
            Node::Edge(kind) => {
                let before = at > 0 && is_word(self.text[at - 1]);
                let after = here.is_some_and(is_word);
                let fits = match kind {
                    'b' => before != after,
                    'B' => before == after,
                    '<' => !before && after,
                    _ => before && !after,
                };
                fits && rest(self, at)
            }
            Node::Start => at == 0 && rest(self, at),
            Node::End => here.is_none() && rest(self, at),
            Node::Group(number, alternatives) => self.any(alternatives, at, &mut |m, end| {
                let before = m.spans[*number].replace((at, end));
                let found = rest(m, end);
                if !found {
                    m.spans[*number] = before;
                }
                found
            }),
            Node::Repeat(inner, least, most) => self.repeat(inner, *least, *most, at, rest),
        }
    }

    fn repeat(
        &mut self,
        node: &Node,
        least: usize,
        most: Option<usize>,
        at: usize,
        rest: &mut Rest,
    ) -> bool {
        // One character at a time needs no recursion.
        if matches!(node, Node::Char(_) | Node::Any | Node::Class { .. }) {
            let run = self.text[at..]
                .iter()
                .take(most.unwrap_or(usize::MAX))
                .take_while(|c| node.takes(**c, self.any_case))
                .count();
            self.steps += run;
            return (least..=run).rev().any(|n| rest(self, at + n));
        }
        // Long runs would use up the stack.
        if at > 4000 {
            self.steps = STEPS + 1;
            return false;
        }
        let again = most != Some(0)
            && self.node(node, at, &mut |m, next| {
                // A turn that matched nothing would go on for ever.
                next != at
                    && m.repeat(
                        node,
                        least.saturating_sub(1),
                        most.map(|n| n - 1),
                        next,
                        rest,
                    )
            });
        again || (least == 0 && rest(self, at))
    }
}

#[cfg(test)]
mod tests {
    use super::Regex;

    fn find(pattern: &str, text: &str) -> Option<Vec<String>> {
        Regex::new(pattern).unwrap().captures(text).unwrap()
    }

    #[test]
    fn matches_the_usual_forms() {
        assert_eq!(
            find("([0-9]+)\\.([0-9]+)", "v1.22 x"),
            Some(vec!["1.22".into(), "1".into(), "22".into()])
        );
        assert!(find("^a(b|cd)*e?$", "abcdbe").is_some());
        assert!(find("^[[:alpha:]_][^ ]{2,3}$", "_abc").is_some());
        assert!(find("^a{2}$", "aaa").is_none());
        assert!(find("(x*)*y", "xxxxz").is_none());
        assert!(find("^(a+)-\\1$", "aa-aa").is_some());
        assert!(find("^(a+)-\\1$", "aa-a").is_none());
        assert_eq!(find("\\bto\\w+", "into tomb"), Some(vec!["tomb".into()]));
        assert!(find("^\\d+\\s\\D\\W$", "42 x.").is_some());
        assert!(find("\\<b.*a\\>", "a ba.").is_some());
        assert!(find("o\\B", "o").is_none());
        let long = "x".repeat(50_000);
        assert!(find("^x*y?$", &long).is_some());
        assert!(Regex::new("\\1(a)").is_err());
        assert!(Regex::new("a(").is_err());
        assert!(Regex::new("*a").is_err());
    }
}
