//! Takes passwords and keys out of text before it leaves the machine.
//!
//! This is stricter than the redaction in the activity log
//! ([`crate::logging::redact`]): it works on any text rather than on one
//! command, and when in doubt it hides too much. It still cannot recognize
//! every secret, so callers show the result to the user before sending it.

const HIDDEN: &str = "***";
/// Shorter known values would hit too many ordinary words.
const MIN_KNOWN: usize = 4;

/// Names that hold a secret when they contain one of these ...
const SECRET_PARTS: [&str; 11] = [
    "PASSWORD",
    "PASSWD",
    "PASSPHRASE",
    "SECRET",
    "TOKEN",
    "APIKEY",
    "CREDENTIAL",
    "ACCESSKEY",
    "PRIVATEKEY",
    "AUTHORIZATION",
    "COOKIE",
];
/// ... or end with one of these.
const SECRET_ENDS: [&str; 4] = ["PASS", "KEY", "AUTH", "PWD"];

/// How well-known services start their keys.
const KEY_PREFIXES: [&str; 25] = [
    "sk-",
    "sk_",
    "rk_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "eyJ",
    "npm_",
    "pypi-",
    "hf_",
    "hvs.",
    "SG.",
];

/// `text` with everything that looks like a secret, and every one of the
/// `known` secret values, replaced by `***`.
pub fn scrub(text: &str, known: &[String]) -> String {
    let mut text = hide_private_keys(text);
    let mut known: Vec<&String> = known
        .iter()
        .filter(|k| k.chars().count() >= MIN_KNOWN)
        .collect();
    known.sort_by_key(|k| std::cmp::Reverse(k.len()));
    for k in known {
        text = text.replace(k.as_str(), HIDDEN);
    }
    let lines: Vec<String> = text.split('\n').map(scrub_line).collect();
    lines.join("\n")
}

/// Does a variable, setting or option of this name hold a secret?
pub fn is_secret_name(name: &str) -> bool {
    let n: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    n != "OLDPWD"
        && (SECRET_PARTS.iter().any(|p| n.contains(p))
            || SECRET_ENDS.iter().any(|e| n.ends_with(e)))
}

/// PEM private keys, also when their newlines were escaped. One without an end
/// hides the rest of the text.
fn hide_private_keys(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("-----BEGIN ") {
        let label = &rest[start + 11..];
        let is_private = label
            .find("-----")
            .is_some_and(|end| label[..end].contains("PRIVATE KEY"));
        if !is_private {
            out.push_str(&rest[..start + 11]);
            rest = label;
            continue;
        }
        out.push_str(&rest[..start]);
        out.push_str(HIDDEN);
        rest = label
            .find("-----END ")
            .and_then(|e| {
                let tail = &label[e + 9..];
                tail.find("-----").map(|d| &tail[d + 5..])
            })
            .unwrap_or("");
    }
    out.push_str(rest);
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`')
}

/// The options with which programs in this line take a password.
struct Clients {
    /// `-pSECRET` and `-p SECRET`.
    p: bool,
    /// `-u USER:SECRET`.
    user: bool,
    /// `-a SECRET`, and the AUTH command.
    redis: bool,
    /// `-w SECRET`.
    ldap: bool,
}

impl Clients {
    fn of(line: &str) -> Clients {
        let l = line.to_ascii_lowercase();
        let has = |names: &[&str]| names.iter().any(|n| l.contains(n));
        Clients {
            p: has(&["mysql", "mariadb", "sshpass", "mongo", " login "]),
            user: has(&["curl", "wget"]),
            redis: has(&["redis", "valkey"]),
            ldap: has(&["ldap"]),
        }
    }
}

struct Line<'a> {
    c: &'a [char],
    out: String,
}

impl Line<'_> {
    fn skip_space(&self, mut i: usize) -> usize {
        while self.c.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        i
    }

    fn copy(&mut self, from: usize, to: usize) -> usize {
        self.out.extend(&self.c[from..to]);
        to
    }

    /// An opening quote at `i`, possibly behind backslashes: the index after
    /// it, the quote, and whether it was escaped.
    fn quote_at(&self, i: usize) -> Option<(usize, char, bool)> {
        let mut q = i;
        while self.c.get(q) == Some(&'\\') {
            q += 1;
        }
        let c = *self.c.get(q).filter(|c| is_quote(**c))?;
        Some((q + 1, c, q > i))
    }

    /// Where the quoted text that starts at `i` ends (before the closing
    /// quote and its backslashes), or the end of the line.
    fn quoted_end(&self, i: usize, quote: char, escaped: bool) -> usize {
        for j in i..self.c.len() {
            if self.c[j] != quote {
                continue;
            }
            let slashes = (i..j).rev().take_while(|&k| self.c[k] == '\\').count();
            if escaped && slashes > 0 {
                return j - slashes;
            }
            if !escaped && slashes % 2 == 0 {
                return j;
            }
        }
        self.c.len()
    }

    /// The end of an unquoted value, which may contain quoted parts.
    fn bare_end(&self, mut i: usize) -> usize {
        while let Some(&c) = self.c.get(i) {
            if c.is_whitespace() {
                break;
            }
            if c == '\\' {
                match self.c.get(i + 1) {
                    Some(n) if is_quote(*n) => break,
                    _ => i += 2,
                }
                continue;
            }
            if is_quote(c) {
                // A quote before more text opens a quoted part of the value;
                // otherwise it closes a string that the value is in.
                match self.c.get(i + 1) {
                    Some(n) if is_word(*n) => i = self.quoted_end(i + 1, c, false),
                    _ => break,
                }
            }
            i += 1;
        }
        i.min(self.c.len())
    }

    /// Hide the value at `i`; with `after_colon`, only what follows its first
    /// colon (`user:password`).
    fn hide_value(&mut self, i: usize, after_colon: bool) -> usize {
        let (start, end) = match self.quote_at(i) {
            Some((s, q, esc)) => (s, self.quoted_end(s, q, esc)),
            None => (i, self.bare_end(i)),
        };
        self.copy(i, start);
        let from = if after_colon {
            match self.c[start..end].iter().position(|c| *c == ':') {
                Some(p) => start + p + 1,
                None => return self.copy(start, end),
            }
        } else {
            start
        };
        self.copy(start, from);
        if end > from {
            self.out.push_str(HIDDEN);
        }
        end
    }

    /// Hide everything up to `quote`, or to the end of the line.
    fn hide_rest(&mut self, i: usize, quote: Option<char>) -> usize {
        let end = match quote {
            Some(q) => self.quoted_end(i, q, false),
            None => self.c.len(),
        };
        if end > i {
            self.out.push_str(HIDDEN);
        }
        end
    }
}

fn scrub_line(line: &str) -> String {
    let c: Vec<char> = line.chars().collect();
    let clients = Clients::of(line);
    let mut l = Line {
        c: &c,
        out: String::with_capacity(line.len()),
    };
    let mut i = 0;
    let mut last_word = String::new();
    while i < c.len() {
        if c[i..].starts_with(&[':', '/', '/']) {
            i = l.copy(i, i + 3);
            // `user:password@` in a URL. A password may hold an unescaped `/`.
            let end = (i..c.len())
                .find(|&j| c[j].is_whitespace() || is_quote(c[j]))
                .unwrap_or(c.len());
            if let Some(at) = (i..end).rev().find(|&j| c[j] == '@') {
                if let Some(colon) = (i..at).find(|&j| c[j] == ':') {
                    l.copy(i, colon + 1);
                    l.out.push_str(HIDDEN);
                    i = at;
                }
            }
            continue;
        }
        if !is_word(c[i]) {
            i = l.copy(i, i + 1);
            continue;
        }
        let end = (i..c.len()).find(|&j| !is_word(c[j])).unwrap_or(c.len());
        let word: String = c[i..end].iter().collect();
        let previous = std::mem::replace(&mut last_word, word.to_ascii_lowercase());
        let lower = last_word.as_str();
        let next = l.skip_space(end);
        let spaced = next > end && next < c.len();

        // NAME=value, name: value, "name": "value"
        if is_secret_name(&word) {
            let after_quote = l.quote_at(end).map_or(end, |(q, _, _)| q);
            let sep = l.skip_space(after_quote);
            if matches!(c.get(sep), Some(':' | '=')) {
                let mut v = sep + 1;
                while matches!(c.get(v), Some('=' | '>')) {
                    v += 1;
                }
                let v = l.skip_space(v);
                let is_dir = lower.ends_with("pwd") && matches!(c.get(v), Some('/' | '~'));
                if !is_dir {
                    let open = (i > 0 && is_quote(c[i - 1])).then(|| c[i - 1]);
                    l.copy(i, v);
                    // Header values have several words.
                    let header = lower.ends_with("authorization") || lower.ends_with("cookie");
                    i = if header && l.quote_at(v).is_none() {
                        l.hide_rest(v, open)
                    } else {
                        l.hide_value(v, false)
                    };
                    continue;
                }
            } else if spaced && (word.starts_with('-') || l.quote_at(next).is_some()) {
                // --password value, PASSWORD 'value'
                l.copy(i, next);
                i = l.hide_value(next, false);
                continue;
            }
        }

        let hide_next = spaced
            && (matches!(lower, "bearer" | "requirepass" | "masterauth")
                || (lower == "by" && previous == "identified")
                || (clients.p && word == "-p")
                || (clients.redis && word == "-a")
                || (clients.ldap && word == "-w"));
        let user_next =
            spaced && clients.user && matches!(word.as_str(), "-u" | "--user" | "--proxy-user");
        if hide_next || user_next {
            l.copy(i, next);
            i = l.hide_value(next, user_next);
        } else if clients.redis && spaced && lower == "auth" {
            l.copy(i, next);
            i = l.hide_rest(next, None);
        } else if clients.p && word.starts_with("-p") && (word.len() > 2 || end < c.len()) {
            // -pSECRET, where the secret may start with any character
            l.copy(i, i + 2);
            i = l.hide_value(i + 2, false);
        } else if clients.user && word.starts_with("-u") && word.len() > 2 {
            l.copy(i, i + 2);
            i = l.hide_value(i + 2, true);
        } else if let Some(end) = key_end(&c, i) {
            l.out.push_str(HIDDEN);
            i = end;
        } else {
            i = l.copy(i, end);
        }
    }
    l.out
}

/// The end of a key that starts at `i`: it begins like a well-known one, or is
/// long and random.
fn key_end(c: &[char], i: usize) -> Option<usize> {
    let run = |extra: &[char]| {
        (i..c.len())
            .find(|&j| !(is_word(c[j]) || extra.contains(&c[j])))
            .unwrap_or(c.len())
    };
    let text = |end: usize| c[i..end].iter().collect::<String>();

    let end = run(&[]);
    let word = text(end);
    if word.len() >= 16 && KEY_PREFIXES.iter().any(|p| word.starts_with(p)) {
        return Some(end);
    }
    let random = |s: &str| {
        let has = |f: fn(&char) -> bool| s.chars().any(|c| f(&c));
        let mixed = has(char::is_ascii_uppercase) && has(char::is_ascii_lowercase);
        let hex = s.chars().all(|c| c.is_ascii_hexdigit());
        s.is_ascii()
            && has(char::is_ascii_digit)
            && has(char::is_ascii_alphabetic)
            && (mixed || hex)
    };
    let end = run(&['+', '=']);
    let word = text(end);
    if word.len() >= 32 && !word.contains('.') && random(&word) {
        return Some(end);
    }
    // AWS secret keys: 40 characters of base64, slashes included.
    let end = run(&['+', '/', '=']);
    let word = text(end);
    (word.len() == 40
        && word.contains(['/', '+'])
        && !word.contains(['.', '-', '_'])
        && random(&word))
    .then_some(end)
}
