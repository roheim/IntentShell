//! The command mode of `set -o vi`: moving about and changing the line with
//! single letters.

use crate::editor::{Editor, Step};
use crate::keys::Keymap;

/// What the command mode remembers.
#[derive(Default)]
pub(crate) struct State {
    /// `R`: typing replaces what is there.
    pub(crate) replaces: bool,
    /// The keys of the last change, for `.`.
    change: Vec<u8>,
    /// The change goes on until Esc.
    changing: bool,
    /// The last `f`, `F`, `t` or `T` and its character.
    find: Option<(char, char)>,
    /// The last text of `/` or `?`, and whether it goes to older commands.
    search: Option<(String, bool)>,
}

/// Which characters belong together: white space, words and the rest. For the
/// capital letters everything but white space is one kind.
fn kind(c: char, big: bool) -> u8 {
    match c {
        c if c.is_whitespace() => 0,
        c if big || c.is_alphanumeric() || c == '_' => 1,
        _ => 2,
    }
}

impl Editor<'_> {
    /// Esc: from typing to commands.
    pub(crate) fn vi_escape(&mut self) {
        if self.map == Keymap::ViInsert {
            self.map = Keymap::ViCommand;
            self.vi.replaces = false;
            self.typed = false;
            self.cursor = self.cursor.saturating_sub(1);
            if std::mem::take(&mut self.vi.changing) {
                self.vi.change = self.keys.recorded.clone();
            }
        }
    }

    /// Start typing at `at`, as part of a change.
    fn vi_type(&mut self, at: usize) -> Step {
        self.cursor = at.min(self.buf.len());
        self.map = Keymap::ViInsert;
        self.vi.changing = true;
        Step::Go
    }

    /// The key `c` in command mode, and those that belong to it.
    pub(crate) fn vi_key(&mut self, c: char) -> Step {
        // All of them but the first are read below.
        let mut first = [0u8; 4];
        self.keys.recorded = c.encode_utf8(&mut first).as_bytes().to_vec();
        let before = self.buf.clone();
        let step = self.vi_command(c).unwrap_or(Step::Go);
        if self.map == Keymap::ViCommand {
            let last = self.buf.len().saturating_sub(1);
            self.cursor = self.cursor.min(last);
            if self.buf != before
                && !matches!(
                    c,
                    'u' | 'U' | 'j' | 'k' | '-' | '+' | 'G' | '/' | '?' | 'n' | 'N' | '.'
                )
            {
                self.vi.change = self.keys.recorded.clone();
            }
        }
        step
    }

    fn vi_next(&mut self) -> Option<char> {
        let key = self.keys.next()?;
        self.keys.character(key).filter(|c| *c != '\u{1b}')
    }

    /// The number in front of a command, and the command.
    fn vi_count(&mut self, mut c: char) -> Option<(Option<usize>, char)> {
        let mut count = None;
        while c.is_ascii_digit() && (c != '0' || count.is_some()) {
            let digit = c as usize - '0' as usize;
            count = Some((count.unwrap_or(0) * 10 + digit).min(10_000));
            c = self.vi_next()?;
        }
        Some((count, c))
    }

    /// `None` if the keys mean nothing.
    fn vi_command(&mut self, c: char) -> Option<Step> {
        let (count, c) = self.vi_count(c)?;
        let times = count.unwrap_or(1);
        let end = self.buf.len();
        if let 'd' | 'c' | 'y' = c {
            let motion = self.vi_next()?;
            let (more, motion) = self.vi_count(motion)?;
            let times = times * more.unwrap_or(1);
            let (from, to) = if motion == c {
                (0, end)
            } else {
                let given = more.or(count).map(|_| times);
                let (target, inclusive) = match (c, motion) {
                    ('c', 'w' | 'W') if times == 1 || self.vi_on_word() => {
                        self.vi_word_end(motion == 'W', times)
                    }
                    _ => self.vi_motion(motion, given)?,
                };
                let to = target.max(self.cursor) + usize::from(inclusive && target >= self.cursor);
                (target.min(self.cursor), to.min(end))
            };
            return Some(self.vi_operate(c, from, to));
        }
        if let Some((target, _)) = self.vi_motion(c, count) {
            self.cursor = target;
            return Some(Step::Go);
        }
        match c {
            'i' => return Some(self.vi_type(self.cursor)),
            'a' => return Some(self.vi_type(self.cursor + 1)),
            'I' => {
                let start = self.vi_first();
                return Some(self.vi_type(start));
            }
            'A' => return Some(self.vi_type(end)),
            'R' => {
                self.vi.replaces = true;
                return Some(self.vi_type(self.cursor));
            }
            's' => return Some(self.vi_operate('c', self.cursor, (self.cursor + times).min(end))),
            'S' => return Some(self.vi_operate('c', 0, end)),
            'C' => return Some(self.vi_operate('c', self.cursor, end)),
            'D' => return Some(self.vi_operate('d', self.cursor, end)),
            'Y' => return Some(self.vi_operate('y', self.cursor, end)),
            'x' => return Some(self.vi_operate('d', self.cursor, (self.cursor + times).min(end))),
            'X' => {
                let from = self.cursor.saturating_sub(times);
                return Some(self.vi_operate('d', from, self.cursor));
            }
            'r' => {
                let with = self.vi_next()?;
                let times = times.min(end - self.cursor);
                if times == 0 {
                    return None;
                }
                self.keep();
                self.buf[self.cursor..self.cursor + times].fill(with);
                self.cursor += times - 1;
            }
            '~' => {
                self.keep();
                for _ in 0..times.min(end - self.cursor) {
                    let c = self.buf[self.cursor];
                    let turned = match c.is_lowercase() {
                        true => c.to_uppercase().next(),
                        false => c.to_lowercase().next(),
                    };
                    self.buf[self.cursor] = turned.unwrap_or(c);
                    self.cursor += 1;
                }
            }
            'p' | 'P' => {
                let cut = self.shell.bindings.cut.repeat(times);
                if cut.is_empty() {
                    return None;
                }
                self.keep();
                let at = (self.cursor + usize::from(c == 'p')).min(end);
                self.cursor = at + cut.len() - 1;
                self.buf.splice(at..at, cut);
            }
            'u' => return Some(self.act(crate::keys::Action::Undo)),
            'U' => return Some(self.act(crate::keys::Action::RevertLine)),
            '.' => {
                for key in self.vi.change.clone().into_iter().rev() {
                    self.keys.queued.push_front(key);
                }
            }
            'k' | '-' => {
                for _ in 0..times {
                    self.older(false);
                }
                self.cursor = 0;
            }
            'j' | '+' => {
                for _ in 0..times {
                    self.newer();
                }
                self.cursor = 0;
            }
            'G' => match count {
                None => return Some(self.act(crate::keys::Action::BeginningOfHistory)),
                Some(n) => {
                    let entry = self.shell.history.entries.get(n.checked_sub(1)?)?;
                    let command = entry.command.clone();
                    self.keep();
                    self.set_line(&command);
                    self.cursor = 0;
                }
            },
            '/' | '?' => self.vi_search(c)?,
            'n' | 'N' => {
                let (text, older) = self.vi.search.clone()?;
                self.vi_find_command(&text, older == (c == 'n'));
            }
            '_' => {
                self.cursor = (self.cursor + 1).min(end);
                if end > 0 {
                    self.insert(' ');
                }
                self.act(crate::keys::Action::YankLastArg);
                let at = self.cursor;
                return Some(self.vi_type(at));
            }
            '=' => return Some(self.act(crate::keys::Action::PossibleCompletions)),
            '\\' => {
                self.cursor = (self.cursor + 1).min(end);
                self.act(crate::keys::Action::Complete);
                let at = self.cursor;
                return Some(self.vi_type(at));
            }
            '#' => return Some(self.act(crate::keys::Action::InsertComment)),
            'v' => return Some(self.edit_and_execute()),
            _ => return None,
        }
        Some(Step::Go)
    }

    /// `d`, `c` or `y` for the characters from `from` to `to`.
    fn vi_operate(&mut self, operator: char, from: usize, to: usize) -> Step {
        if operator == 'y' {
            self.shell.bindings.cut = self.buf[from..to].to_vec();
            return Step::Go;
        }
        if from < to {
            self.remove(from, to, true);
        } else {
            self.keep();
        }
        if operator == 'd' {
            return Step::Go;
        }
        // What is typed now is undone together with it.
        self.typed = true;
        self.vi_type(from)
    }

    fn vi_on_word(&self) -> bool {
        let here = self.buf.get(self.cursor);
        here.is_some_and(|c| !c.is_whitespace())
    }

    /// What `cw` changes: to the end of the word, without the white space after
    /// it. Unlike `e` it stays there if that is where the cursor is.
    fn vi_word_end(&mut self, big: bool, times: usize) -> (usize, bool) {
        let kind = |i: usize| self.buf.get(i).map(|c| kind(*c, big));
        let ends = kind(self.cursor) != kind(self.cursor + 1);
        // Of white space it takes a single character.
        if times == 1 && (ends || !self.vi_on_word()) {
            return (self.cursor, true);
        }
        let motion = if big { 'E' } else { 'e' };
        let times = times - usize::from(ends);
        let found = self.vi_motion(motion, Some(times));
        found.unwrap_or((self.cursor, true))
    }

    /// The first character that is not white space.
    fn vi_first(&self) -> usize {
        let blank = self.buf.iter().take_while(|c| c.is_whitespace());
        blank.count().min(self.buf.len())
    }

    /// Where the motion `c` leads, and whether an operator takes the character
    /// there too. `None` if it is no motion or leads nowhere.
    fn vi_motion(&mut self, c: char, count: Option<usize>) -> Option<(usize, bool)> {
        let times = count.unwrap_or(1);
        let end = self.buf.len();
        let mut at = self.cursor;
        let exclusive = |at: usize| Some((at, false));
        match c {
            'h' => exclusive(at.saturating_sub(times)),
            'l' | ' ' => exclusive((at + times).min(end)),
            '0' => exclusive(0),
            '^' => exclusive(self.vi_first()),
            '$' => exclusive(end),
            '|' => exclusive((times - 1).min(end)),
            'w' | 'W' => {
                let kind = |i: usize| self.buf.get(i).map(|x| kind(*x, c == 'W'));
                for _ in 0..times {
                    let start = kind(at);
                    while start.is_some_and(|k| k != 0) && kind(at) == start {
                        at += 1;
                    }
                    while kind(at) == Some(0) {
                        at += 1;
                    }
                }
                exclusive(at)
            }
            'b' | 'B' => {
                let kind = |i: usize| kind(self.buf[i], c == 'B');
                for _ in 0..times {
                    while at > 0 && kind(at - 1) == 0 {
                        at -= 1;
                    }
                    if at > 0 {
                        let word = kind(at - 1);
                        while at > 0 && kind(at - 1) == word {
                            at -= 1;
                        }
                    }
                }
                exclusive(at)
            }
            'e' | 'E' => {
                let kind = |i: usize| self.buf.get(i).map(|x| kind(*x, c == 'E'));
                for _ in 0..times {
                    at += 1;
                    while kind(at) == Some(0) {
                        at += 1;
                    }
                    let word = kind(at);
                    while word.is_some() && kind(at + 1) == word {
                        at += 1;
                    }
                }
                Some((at.min(end.saturating_sub(1)), true))
            }
            'f' | 'F' | 't' | 'T' => {
                let wanted = self.vi_next()?;
                self.vi.find = Some((c, wanted));
                self.vi_find(c, wanted, times, false)
            }
            ';' | ',' => {
                let (how, wanted) = self.vi.find?;
                let turned = match (c, how.is_lowercase()) {
                    (';', _) => how,
                    (_, true) => how.to_ascii_uppercase(),
                    _ => how.to_ascii_lowercase(),
                };
                self.vi_find(turned, wanted, times, true)
            }
            '%' => {
                const PAIRS: &str = "()[]{}";
                let from = (at..end).find(|i| PAIRS.contains(self.buf[*i]))?;
                let place = PAIRS.find(self.buf[from])?;
                let other = PAIRS.as_bytes()[place ^ 1] as char;
                let mut depth = 0;
                let mut i = from;
                loop {
                    if self.buf[i] == self.buf[from] {
                        depth += 1;
                    } else if self.buf[i] == other {
                        depth -= 1;
                    }
                    if depth == 0 {
                        return Some((i, true));
                    }
                    i = match place % 2 {
                        0 if i + 1 < end => i + 1,
                        1 => i.checked_sub(1)?,
                        _ => return None,
                    };
                }
            }
            _ => None,
        }
    }

    /// `f`, `F`, `t` and `T`: to the character `wanted`, or next to it.
    fn vi_find(&self, how: char, wanted: char, times: usize, again: bool) -> Option<(usize, bool)> {
        let forward = how.is_lowercase();
        let near = matches!(how, 't' | 'T');
        // `t` again must not find the character it stopped in front of.
        let skip = usize::from(near && again && times == 1);
        let hit = |i: &usize| self.buf[*i] == wanted;
        let found = match forward {
            true => (self.cursor + 1 + skip..self.buf.len())
                .filter(hit)
                .nth(times.max(1) - 1)?,
            false => (0..self.cursor.saturating_sub(skip))
                .rev()
                .filter(hit)
                .nth(times.max(1) - 1)?,
        };
        Some(match (forward, near) {
            (true, false) => (found, true),
            (true, true) => (found - 1, true),
            (false, false) => (found, false),
            (false, true) => (found + 1, false),
        })
    }

    /// Ask for the text of `/` or `?`, and go to the command that has it.
    fn vi_search(&mut self, c: char) -> Option<()> {
        let line = (self.buf.clone(), self.cursor);
        let mut text = String::new();
        loop {
            self.set_line(&format!("{c}{text}"));
            self.render();
            match self.keys.next() {
                Some(b'\r' | b'\n') => break,
                Some(127 | 8) if !text.is_empty() => {
                    text.pop();
                }
                Some(key) if key >= 32 && key != 127 => text.extend(self.keys.character(key)),
                _ => {
                    (self.buf, self.cursor) = line;
                    return None;
                }
            }
        }
        (self.buf, self.cursor) = line;
        // Without a text it is the one of last time.
        let older = c == '/';
        if text.is_empty() {
            text = self.vi.search.take()?.0;
        }
        self.vi.search = Some((text.clone(), older));
        self.vi_find_command(&text, older);
        Some(())
    }

    fn vi_find_command(&mut self, text: &str, older: bool) {
        let before = (self.buf.clone(), self.cursor);
        loop {
            let line = self.buf.clone();
            if older {
                self.older(false);
            } else {
                self.newer();
            }
            if self.buf == line {
                (self.buf, self.cursor) = before;
                return;
            }
            let fits = match text.strip_prefix('^') {
                Some(start) => self.text().starts_with(start),
                None => self.text().contains(text),
            };
            if fits {
                self.cursor = 0;
                return;
            }
        }
    }
}
