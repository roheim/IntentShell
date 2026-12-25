use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::time::Duration;

use crate::ansi::{
    display_width, paint, BOLD, BRIGHT_CYAN, BRIGHT_MAGENTA, CYAN, DIM, GRAY, GREEN, YELLOW,
};
use crate::complete::CompletionResult;
use crate::explain::explain_command;
use crate::highlight::highlight_line;
use crate::intent::looks_like_natural_language;
use crate::keys::{Action, Binding, Keymap};
use crate::shell::Shell;
use crate::sys::{self, RawModeGuard, Ready};

pub enum ReadResult {
    Line(String),
    Eof,
    Interrupted,
}

/// What is being typed.
#[derive(Clone, Copy, PartialEq)]
enum Typing {
    Command,
    /// More of a command that goes on over several lines.
    Continuation,
    /// Text for `read -e`: no colors and no suggestions.
    Text,
}

pub fn read_line_interactive(shell: &mut Shell, prompt: &str, continuation: bool) -> ReadResult {
    let typing = match continuation {
        true => Typing::Continuation,
        false => Typing::Command,
    };
    edit(shell, prompt, typing, "")
}

/// Read a line of text with the keys of the prompt, starting with `initial`.
pub fn read_text(shell: &mut Shell, prompt: &str, initial: &str) -> ReadResult {
    edit(shell, prompt, Typing::Text, initial)
}

/// How long a key that may be the start of others, as Esc is of the arrows,
/// waits for them.
const AFTER_ESCAPE: Duration = Duration::from_millis(50);
const AFTER_KEY: Duration = Duration::from_millis(500);

/// So many keys can come from macros before one has to be typed. It ends a
/// macro that calls itself.
const MACRO_KEYS: usize = 20_000;

/// Where the keys come from.
pub(crate) struct Keys {
    /// Standard input, read without a buffer: what is not asked for is left to
    /// the commands that run.
    file: Option<File>,
    /// Keys of a macro, or of the change that `.` repeats.
    pub(crate) queued: VecDeque<u8>,
    from_macros: usize,
    /// What was read since the last command of `vi` began.
    pub(crate) recorded: Vec<u8>,
}

thread_local! {
    /// The console of Windows hands over more than one key at a time.
    static TYPED: RefCell<VecDeque<u8>> = const { RefCell::new(VecDeque::new()) };
}

impl Keys {
    fn new() -> Keys {
        Keys {
            file: sys::standard_file(0).ok(),
            queued: VecDeque::new(),
            from_macros: 0,
            recorded: Vec::new(),
        }
    }

    /// The next byte, or `None` at the end of the input.
    pub(crate) fn next(&mut self) -> Option<u8> {
        let key = self.read()?;
        self.recorded.push(key);
        Some(key)
    }

    fn read(&mut self) -> Option<u8> {
        if let Some(key) = self.queued.pop_front() {
            self.from_macros += 1;
            if self.from_macros < MACRO_KEYS {
                return Some(key);
            }
            self.queued.clear();
        }
        self.from_macros = 0;
        let mut key = [0u8; 1];
        loop {
            let got = if cfg!(windows) {
                if let Some(key) = TYPED.with(|t| t.borrow_mut().pop_front()) {
                    return Some(key);
                }
                let mut many = [0u8; 8192];
                let got = io::stdin().read(&mut many);
                if let Ok(n) = got {
                    TYPED.with(|t| t.borrow_mut().extend(&many[..n]));
                }
                got.map(|n| (n, true))
            } else {
                self.file.as_mut()?.read(&mut key).map(|n| (n, false))
            };
            match got {
                Ok((0, _)) => return None,
                Ok((_, true)) => {}
                // The terminal turns Enter into the end of a line.
                Ok(_) if key[0] == b'\n' => return Some(b'\r'),
                Ok(_) => return Some(key[0]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
    }

    /// Does a key come within `limit`?
    fn ready(&self, limit: Duration) -> bool {
        if !self.queued.is_empty() || TYPED.with(|t| !t.borrow().is_empty()) {
            return true;
        }
        // Letting go of a key is news for a console, but nothing to read.
        if cfg!(windows) {
            return false;
        }
        self.waits(limit)
    }

    fn waits(&self, limit: Duration) -> bool {
        let Some(file) = &self.file else {
            return true;
        };
        !matches!(sys::wait_readable(file, Some(limit)), Ok(Ready::No))
    }

    /// The rest of the character that starts with `first`.
    pub(crate) fn character(&mut self, first: u8) -> Option<char> {
        let mut bytes = vec![first];
        for _ in 1..utf8_char_len(first) {
            bytes.push(self.next()?);
        }
        String::from_utf8(bytes).ok()?.chars().next()
    }
}

/// The line that is being typed.
pub(crate) struct Editor<'a> {
    pub(crate) shell: &'a mut Shell,
    prompt: String,
    typing: Typing,
    pub(crate) keys: Keys,
    guard: Option<RawModeGuard>,
    pub(crate) map: Keymap,
    pub(crate) buf: Vec<char>,
    pub(crate) cursor: usize,
    initial: Vec<char>,
    /// Commands of the history that fit, the one that is shown, and the line
    /// before the first of them.
    matches: Vec<String>,
    shown: Option<usize>,
    kept: Vec<char>,
    /// Earlier states of the line.
    past: Vec<(Vec<char>, usize)>,
    /// The last key typed a character. They are undone together.
    pub(crate) typed: bool,
    /// The last key was `yank-last-arg`: how far back, and what it put in.
    last_arg: Option<(usize, usize)>,
    pub(crate) vi: crate::vikeys::State,
}

/// What a key leads to.
pub(crate) enum Step {
    Go,
    Done(ReadResult),
}

fn edit(shell: &mut Shell, prompt: &str, typing: Typing, initial: &str) -> ReadResult {
    let guard = match RawModeGuard::enter() {
        Ok(g) => g,
        Err(_) => {
            // Fallback to plain line read if terminal doesn't support termios
            print!("{prompt}");
            let _ = io::stdout().flush();
            let mut line = String::new();
            return match io::stdin().read_line(&mut line) {
                Ok(0) => ReadResult::Eof,
                Ok(_) => ReadResult::Line(line.trim_end_matches(&['\n', '\r'][..]).to_string()),
                Err(_) => ReadResult::Eof,
            };
        }
    };
    let initial: Vec<char> = initial.chars().collect();
    let map = match shell.options.vi {
        true => Keymap::ViInsert,
        false => Keymap::Emacs,
    };
    let mut editor = Editor {
        shell,
        prompt: prompt.to_string(),
        typing,
        keys: Keys::new(),
        guard: Some(guard),
        map,
        cursor: initial.len(),
        buf: initial.clone(),
        initial,
        matches: Vec::new(),
        shown: None,
        kept: Vec::new(),
        past: Vec::new(),
        typed: false,
        last_arg: None,
        vi: Default::default(),
    };
    editor.run()
}

fn put(text: &str) {
    let mut stdout = io::stdout();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.flush();
}

/// Text for a terminal in raw mode, which does not go back to the left itself.
fn raw(text: &str) -> String {
    text.replace('\n', "\r\n")
}

impl Editor<'_> {
    fn run(&mut self) -> ReadResult {
        loop {
            self.render();
            let step = match self.next_binding() {
                None => return ReadResult::Eof,
                Some((_, Some(Binding::Run(action)))) => self.act(action),
                Some((_, Some(Binding::Macro(keys)))) => {
                    for key in keys.into_iter().rev() {
                        self.keys.queued.push_front(key);
                    }
                    Step::Go
                }
                Some((_, Some(Binding::Command(command)))) => {
                    self.run_command(&command);
                    Step::Go
                }
                Some((typed, None)) => self.unbound(&typed),
            };
            if let Step::Done(result) = step {
                return result;
            }
        }
    }

    pub(crate) fn text(&self) -> String {
        self.buf.iter().collect()
    }

    pub(crate) fn render(&self) {
        let line = self.text();
        let suggests = self.typing == Typing::Command;
        let active_prompt = if suggests && looks_like_natural_language(&line) {
            self.prompt
                .replace("❯", &paint("✦", &format!("{BOLD}{BRIGHT_MAGENTA}")))
        } else {
            self.prompt.clone()
        };
        let highlighted = match self.typing {
            Typing::Text => line.clone(),
            _ => highlight_line(&line),
        };
        let ghost = match self.suggestion() {
            Some(full) => paint(&full[line.len()..], DIM),
            None => String::new(),
        };
        let column = display_width(&active_prompt) + self.cursor + 1;
        put(&format!(
            "\r\x1b[2K{active_prompt}{highlighted}{ghost}\r\x1b[{column}G"
        ));
    }

    /// The command of the history that is offered behind the cursor.
    fn suggestion(&self) -> Option<&str> {
        let offers = self.typing == Typing::Command && self.cursor == self.buf.len();
        if !offers || self.buf.is_empty() {
            return None;
        }
        self.shell.history.suggest(&self.text())
    }

    /// Read keys until they stand for something, or for nothing.
    fn next_binding(&mut self) -> Option<(Vec<u8>, Option<Binding>)> {
        self.wait_for_key();
        let mut typed = vec![self.keys.next()?];
        loop {
            let found = self.shell.bindings.find(self.map, &typed);
            if !self.shell.bindings.goes_on(self.map, &typed) {
                if found.is_none() && typed[0] == 27 {
                    self.skip_sequence(&typed);
                }
                return Some((typed, found));
            }
            let limit = if typed == [27] {
                AFTER_ESCAPE
            } else {
                AFTER_KEY
            };
            // Without a meaning of its own a key waits for the next one.
            // Esc never does, or it would take away the key after it.
            let decides = found.is_some() || (typed == [27] && self.map == Keymap::ViCommand);
            if decides && !self.keys.ready(limit) {
                return Some((typed, found));
            }
            typed.push(self.keys.next()?);
            // `ab` is bound but `ac` was typed: `a` counts, and then `c`.
            let bindings = &self.shell.bindings;
            let leads = bindings.goes_on(self.map, &typed);
            if !leads && bindings.find(self.map, &typed).is_none() {
                let sequence = typed[0] == 27 && matches!(typed.get(1), Some(b'[' | b'O'));
                let first = bindings.find(self.map, &typed[..1]);
                if !sequence && (first.is_some() || typed[0] >= 32) {
                    for key in typed.drain(1..).rev() {
                        self.keys.queued.push_front(key);
                    }
                    return Some((typed, first));
                }
            }
        }
    }

    /// Read what is left of the sequence of a key that does nothing, such as
    /// `Esc [ 1 5 ~` for F5.
    fn skip_sequence(&mut self, typed: &[u8]) {
        if typed.get(1) != Some(&b'[') {
            return;
        }
        let ended = |keys: &[u8]| keys.iter().any(|b| (0x40..=0x7e).contains(b));
        if ended(typed.get(2..).unwrap_or_default()) {
            return;
        }
        while self.keys.ready(AFTER_ESCAPE) {
            match self.keys.next() {
                Some(key) if !(0x40..=0x7e).contains(&key) => {}
                _ => return,
            }
        }
    }

    /// `set -b`: tell about jobs that end while nothing is typed.
    fn wait_for_key(&mut self) {
        while self.shell.options.notify
            && !self.shell.jobs.is_empty()
            && self.keys.queued.is_empty()
            && !self.keys.waits(Duration::from_millis(200))
        {
            let news = crate::jobs::news(self.shell);
            if !news.is_empty() {
                put(&format!("\r\x1b[2K{}\r\n", news.join("\r\n")));
                self.render();
            }
        }
    }

    /// Remember the line before a change.
    pub(crate) fn keep(&mut self) {
        self.past.push((self.buf.clone(), self.cursor));
        self.typed = false;
        self.shown = None;
    }

    pub(crate) fn insert(&mut self, c: char) {
        if !self.typed {
            self.keep();
            self.typed = true;
        }
        self.shown = None;
        if self.vi.replaces && self.cursor < self.buf.len() {
            self.buf[self.cursor] = c;
        } else {
            self.buf.insert(self.cursor, c);
        }
        self.cursor += 1;
    }

    pub(crate) fn set_line(&mut self, line: &str) {
        self.buf = line.chars().collect();
        self.cursor = self.buf.len();
    }

    /// Take out the characters from `from` to `to`, for `yank` if `cut`.
    pub(crate) fn remove(&mut self, from: usize, to: usize, cut: bool) {
        let (from, to) = (from.min(to), from.max(to).min(self.buf.len()));
        if from >= to {
            return;
        }
        self.keep();
        let taken: Vec<char> = self.buf.drain(from..to).collect();
        self.cursor = from;
        if cut {
            self.shell.bindings.cut = taken;
        }
    }

    fn unbound(&mut self, typed: &[u8]) -> Step {
        let key = typed[0];
        if typed.len() > 1 || key < 32 || key == 127 {
            return Step::Go;
        }
        let Some(c) = self.keys.character(key) else {
            return Step::Go;
        };
        if self.map == Keymap::ViCommand {
            return self.vi_key(c);
        }
        self.insert(c);
        Step::Go
    }

    pub(crate) fn act(&mut self, action: Action) -> Step {
        use Action::*;
        let last_arg = self.last_arg.take();
        if !matches!(action, SelfInsert | Undo) {
            self.typed = false;
        }
        let end = self.buf.len();
        match action {
            AcceptLine => {
                put("\r\n");
                return Step::Done(ReadResult::Line(self.text()));
            }
            Abort => {
                put("^C\r\n");
                return Step::Done(ReadResult::Interrupted);
            }
            EndOfFile if self.buf.is_empty() => {
                put("\r\n");
                return Step::Done(ReadResult::Eof);
            }
            EndOfFile | DeleteChar => self.remove(self.cursor, self.cursor + 1, false),
            BackwardDeleteChar => {
                self.remove(self.cursor.saturating_sub(1), self.cursor, false);
            }
            BeginningOfLine => self.cursor = 0,
            EndOfLine => self.cursor = end,
            BackwardChar => self.cursor = self.cursor.saturating_sub(1),
            ForwardChar if self.cursor < end => self.cursor += 1,
            ForwardChar | AcceptSuggestion => {
                if let Some(line) = self.suggestion().map(str::to_string) {
                    self.keep();
                    self.set_line(&line);
                }
            }
            BackwardWord => move_word_left(&self.buf, &mut self.cursor),
            ForwardWord => move_word_right(&self.buf, &mut self.cursor),
            KillLine => self.remove(self.cursor, end, true),
            BackwardKillLine | UnixLineDiscard => self.remove(0, self.cursor, true),
            KillWholeLine => self.remove(0, end, true),
            KillWord => {
                let mut to = self.cursor;
                while to < end && self.buf[to].is_whitespace() {
                    to += 1;
                }
                while to < end && !self.buf[to].is_whitespace() {
                    to += 1;
                }
                self.remove(self.cursor, to, true);
            }
            BackwardKillWord | UnixWordRubout => {
                let mut from = self.cursor;
                move_word_left(&self.buf, &mut from);
                self.remove(from, self.cursor, true);
            }
            DeleteHorizontalSpace => {
                let blank = |c: &&char| c.is_whitespace();
                let before = self.buf[..self.cursor].iter().rev().take_while(blank);
                let after = self.buf[self.cursor..].iter().take_while(blank);
                let (before, after) = (before.count(), after.count());
                self.remove(self.cursor - before, self.cursor + after, false);
            }
            Yank => {
                self.keep();
                let cut = self.shell.bindings.cut.clone();
                let after = self.cursor + cut.len();
                self.buf.splice(self.cursor..self.cursor, cut);
                self.cursor = after;
            }
            YankLastArg => self.yank_last_arg(last_arg),
            Undo => {
                if let Some((buf, cursor)) = self.past.pop() {
                    (self.buf, self.cursor) = (buf, cursor);
                }
                self.typed = false;
            }
            RevertLine => {
                self.keep();
                self.buf = self.initial.clone();
                self.cursor = self.buf.len();
            }
            TransposeChars => {
                // At the end of the line the last two change places.
                let at = self.cursor.min(end.saturating_sub(1));
                if at > 0 {
                    self.keep();
                    self.buf.swap(at - 1, at);
                    self.cursor = at + 1;
                }
            }
            TransposeWords => self.transpose_words(),
            UpcaseWord | DowncaseWord | CapitalizeWord => self.change_case(action),
            ClearScreen => put("\x1b[2J\x1b[H"),
            RedrawLine | SelfInsert => {}
            ExplainLine => {
                let line = self.text();
                if !line.trim().is_empty() {
                    put(&format!("\r\n{}\r\n", raw(&explain_command(&line))));
                }
            }
            ReverseSearch => {
                let line = self.text();
                if let Some(found) = fuzzy_history_picker(self.shell, &mut self.keys, &line) {
                    self.keep();
                    self.set_line(&found);
                }
            }
            SearchBackward => self.older(true),
            PreviousHistory => self.older(false),
            SearchForward | NextHistory => self.newer(),
            BeginningOfHistory => {
                self.older(false);
                if let Some(oldest) = self.matches.last().cloned() {
                    self.shown = Some(self.matches.len() - 1);
                    self.set_line(&oldest);
                }
            }
            EndOfHistory => {
                if self.shown.take().is_some() {
                    self.buf = self.kept.clone();
                    self.cursor = self.buf.len();
                }
            }
            Complete => self.complete(false),
            PossibleCompletions => self.complete(true),
            QuotedInsert => {
                if let Some(c) = self.keys.next().and_then(|k| self.keys.character(k)) {
                    self.insert(c);
                }
            }
            TabInsert => self.insert('\t'),
            ExpandHistory => self.expand_history(),
            MagicSpace => {
                self.expand_history();
                self.insert(' ');
            }
            InsertComment => {
                put("\r\n");
                return Step::Done(ReadResult::Line(format!("#{}", self.text())));
            }
            EditAndExecute => return self.edit_and_execute(),
            EmacsMode => {
                self.shell.options.vi = false;
                self.map = Keymap::Emacs;
            }
            ViMode => {
                self.shell.options.vi = true;
                self.map = Keymap::ViInsert;
            }
            ViMovementMode => self.vi_escape(),
        }
        Step::Go
    }

    /// Go to an older command. The arrow keys look for those that start like
    /// the line, `fits`.
    pub(crate) fn older(&mut self, fits: bool) {
        let next = match self.shown {
            Some(i) => i + 1,
            None => {
                self.kept = self.buf.clone();
                let start = if fits { self.text() } else { String::new() };
                self.matches = self.shell.history.prefix_matches(&start);
                0
            }
        };
        if let Some(command) = self.matches.get(next).cloned() {
            self.shown = Some(next);
            self.set_line(&command);
        }
    }

    pub(crate) fn newer(&mut self) {
        match self.shown {
            Some(0) => {
                self.shown = None;
                self.buf = self.kept.clone();
                self.cursor = self.buf.len();
            }
            Some(i) => {
                self.shown = Some(i - 1);
                let command = self.matches[i - 1].clone();
                self.set_line(&command);
            }
            None => {}
        }
    }

    /// Put in the last word of the command before. Again, it is the one of the
    /// command before that.
    fn yank_last_arg(&mut self, last: Option<(usize, usize)>) {
        let back = last.map_or(0, |(back, _)| back + 1);
        let entries = &self.shell.history.entries;
        let Some(at) = entries.len().checked_sub(back + 1) else {
            self.last_arg = last;
            return;
        };
        let word = crate::histexp::words(&entries[at].command).pop();
        let word: Vec<char> = word.unwrap_or_default().chars().collect();
        self.keep();
        if let Some((_, length)) = last {
            let from = self.cursor - length;
            self.buf.drain(from..self.cursor);
            self.cursor = from;
        }
        self.last_arg = Some((back, word.len()));
        let after = self.cursor + word.len();
        self.buf.splice(self.cursor..self.cursor, word);
        self.cursor = after;
    }

    fn transpose_words(&mut self) {
        let mut end = self.cursor;
        move_word_right(&self.buf, &mut end);
        while end > 0 && self.buf[end - 1].is_whitespace() {
            end -= 1;
        }
        let mut second = end;
        move_word_left(&self.buf, &mut second);
        let mut first_end = second;
        while first_end > 0 && self.buf[first_end - 1].is_whitespace() {
            first_end -= 1;
        }
        let mut first = first_end;
        move_word_left(&self.buf, &mut first);
        if first_end == 0 || second == end {
            return;
        }
        self.keep();
        let turned = [
            &self.buf[second..end],
            &self.buf[first_end..second],
            &self.buf[first..first_end],
        ]
        .concat();
        self.buf.splice(first..end, turned);
        self.cursor = end;
    }

    fn change_case(&mut self, action: Action) {
        self.keep();
        while self.buf.get(self.cursor).is_some_and(|c| c.is_whitespace()) {
            self.cursor += 1;
        }
        let mut first = true;
        while let Some(c) = self.buf.get(self.cursor).filter(|c| !c.is_whitespace()) {
            let up = action == Action::UpcaseWord || (action == Action::CapitalizeWord && first);
            first = false;
            let changed: Vec<char> = match up {
                true => c.to_uppercase().collect(),
                false => c.to_lowercase().collect(),
            };
            let after = self.cursor + changed.len();
            self.buf.splice(self.cursor..=self.cursor, changed);
            self.cursor = after;
        }
    }

    /// Tab. With `only_list` the line stays as it is.
    fn complete(&mut self, only_list: bool) {
        let line = self.text();
        // The cursor counts characters, and the rest is about bytes.
        let bytes = |chars: &[char]| chars.iter().map(|c| c.len_utf8()).sum::<usize>();
        let at = bytes(&self.buf[..self.cursor]);
        let CompletionResult {
            replacement,
            candidates,
        } = crate::progcomp::tab(self.shell, &line, at);
        let many = candidates.len() > 1;
        if many && (only_list || self.shell.bindings.show_all || replacement == line) {
            let all: Vec<String> = candidates
                .iter()
                .take(24)
                .map(|c| match c.ends_with('/') {
                    true => paint(c, BRIGHT_CYAN),
                    false => c.clone(),
                })
                .collect();
            let more = match candidates.len().saturating_sub(24) {
                0 => String::new(),
                n => paint(&format!("  …(+{n} more)"), DIM),
            };
            put(&format!("\r\n{}{more}\r\n", all.join("  ")));
        }
        if replacement != line && !only_list {
            let after = replacement.chars().count() + self.cursor;
            let after = after.saturating_sub(self.buf.len());
            self.keep();
            self.buf = replacement.chars().collect();
            self.cursor = after.min(self.buf.len());
        }
    }

    fn expand_history(&mut self) {
        let commands: Vec<&str> = self.shell.history.commands().collect();
        match crate::histexp::expand(&self.text(), &commands) {
            Ok(Some(expanded)) => {
                self.keep();
                self.set_line(&expanded.text);
            }
            Ok(None) => {}
            Err(e) => put(&format!("\r\n{e}\r\n")),
        }
    }

    /// Let the user change the line in `$EDITOR`, and run what comes out.
    pub(crate) fn edit_and_execute(&mut self) -> Step {
        put("\r\n");
        self.guard = None;
        let line = self.text() + "\n";
        let changed = crate::scriptcmds::edit(self.shell, &line, None);
        self.guard = RawModeGuard::enter().ok();
        match changed {
            Ok(text) => {
                let text = text.trim_end().to_string();
                put(&(raw(&text) + "\r\n"));
                Step::Done(ReadResult::Line(text))
            }
            Err(e) => {
                put(&format!("intentshell: {e}\r\n"));
                Step::Go
            }
        }
    }

    /// `bind -x`: the command sees the line and the cursor, and may change them.
    fn run_command(&mut self, command: &str) {
        put("\r\x1b[2K");
        self.guard = None;
        let shell = &mut *self.shell;
        let line: String = self.buf.iter().collect();
        shell.set_var("READLINE_LINE", &line);
        shell.set_var("READLINE_POINT", &self.cursor.to_string());
        for name in ["READLINE_LINE", "READLINE_POINT"] {
            // A function that sets them does not keep them for itself.
            shell.globals.insert(name.to_string());
        }
        crate::progcomp::quietly(shell, |shell| crate::exec::eval_script(shell, command));
        crate::ioctx::flush();
        let line = shell.get_var("READLINE_LINE").unwrap_or_default();
        let point = shell.get_var("READLINE_POINT").unwrap_or_default();
        shell.unset_var("READLINE_LINE");
        shell.unset_var("READLINE_POINT");
        self.guard = RawModeGuard::enter().ok();
        let line: Vec<char> = line.chars().collect();
        if line != self.buf {
            self.keep();
            self.buf = line;
        }
        let point = point.trim().parse().unwrap_or(self.cursor);
        self.cursor = point.min(self.buf.len());
    }
}

pub(crate) fn fuzzy_history_picker(
    shell: &Shell,
    keys: &mut Keys,
    initial: &str,
) -> Option<String> {
    let mut query = initial.to_string();
    let mut selected = 0usize;

    loop {
        let matches = shell.history.search_fuzzy(&query);
        let max_show = 6usize.min(matches.len());
        if selected >= max_show && max_show > 0 {
            selected = max_show - 1;
        }

        let mut out = String::new();
        out.push_str("\r\x1b[2K");
        out.push_str(&format!(
            "{} {}  {}",
            paint("⌕ history ›", &format!("{BOLD}{BRIGHT_CYAN}")),
            query,
            paint(
                &format!("({} matches — Enter select, Esc cancel)", matches.len()),
                DIM
            )
        ));
        for (idx, entry) in matches.iter().take(max_show).enumerate() {
            let marker = if idx == selected {
                paint("▸ ", &format!("{BOLD}{GREEN}"))
            } else {
                "  ".to_string()
            };
            let cmd_disp = if idx == selected {
                paint(&entry.command, BOLD)
            } else {
                paint(&entry.command, GRAY)
            };
            out.push_str(&format!("\r\n\x1b[2K  {marker}{cmd_disp}"));
        }
        // Move cursor back up to search line
        if max_show > 0 {
            out.push_str(&format!("\x1b[{max_show}A"));
        }
        let col = display_width("⌕ history › ") + query.chars().count() + 1;
        out.push_str(&format!("\r\x1b[{col}G"));
        let _ = io::stdout().write_all(out.as_bytes());
        let _ = io::stdout().flush();

        let Some(key) = keys.next() else {
            clear_picker_lines(max_show);
            return None;
        };
        match key {
            b'\r' | b'\n' => {
                clear_picker_lines(max_show);
                return matches.get(selected).map(|e| e.command.clone());
            }
            3 | 7 => {
                clear_picker_lines(max_show);
                return None;
            }
            27 => {
                // Arrow or bare Esc
                while keys.ready(AFTER_ESCAPE) {
                    keys.next();
                }
                clear_picker_lines(max_show);
                return None;
            }
            18 => {
                if selected + 1 < max_show {
                    selected += 1;
                } else {
                    selected = 0;
                }
            }
            127 | 8 => {
                query.pop();
                selected = 0;
            }
            ch if ch >= 32 => {
                query.extend(keys.character(ch));
                selected = 0;
            }
            _ => {}
        }
    }
}

fn clear_picker_lines(lines: usize) {
    let mut out = String::new();
    out.push_str("\r\x1b[2K");
    for _ in 0..lines {
        out.push_str("\r\n\x1b[2K");
    }
    if lines > 0 {
        out.push_str(&format!("\x1b[{lines}A"));
    }
    out.push('\r');
    let _ = io::stdout().write_all(out.as_bytes());
    let _ = io::stdout().flush();
}

fn move_word_left(buf: &[char], cursor: &mut usize) {
    while *cursor > 0 && buf[*cursor - 1].is_whitespace() {
        *cursor -= 1;
    }
    while *cursor > 0 && !buf[*cursor - 1].is_whitespace() {
        *cursor -= 1;
    }
}

fn move_word_right(buf: &[char], cursor: &mut usize) {
    while *cursor < buf.len() && !buf[*cursor].is_whitespace() {
        *cursor += 1;
    }
    while *cursor < buf.len() && buf[*cursor].is_whitespace() {
        *cursor += 1;
    }
}

fn utf8_char_len(lead: u8) -> usize {
    if lead & 0x80 == 0 {
        1
    } else if lead & 0xE0 == 0xC0 {
        2
    } else if lead & 0xF0 == 0xE0 {
        3
    } else if lead & 0xF8 == 0xF0 {
        4
    } else {
        1
    }
}

pub fn format_prompt(shell: &Shell) -> String {
    let cwd = shell.cwd_display();
    let branch = shell
        .git_branch()
        .map(|b| format!(" {}", paint(&format!("⎇ {b}"), YELLOW)))
        .unwrap_or_default();
    let extra = match shell.get_var("PROMPT_EXTRA") {
        Some(e) if !e.is_empty() => format!(" {}", paint(&e, DIM)),
        _ => String::new(),
    };
    let branch = format!("{branch}{extra}");
    let status_dot = if shell.last_status == 0 {
        paint("❯", &format!("{BOLD}{CYAN}"))
    } else {
        paint(
            &format!("{} ❯", shell.last_status),
            &format!("{BOLD}{}", crate::ansi::BRIGHT_RED),
        )
    };
    let snap_badge = if shell.config.auto_snapshot {
        paint("↺", DIM)
    } else {
        String::new()
    };
    if snap_badge.is_empty() {
        format!(
            "{} {}{} ",
            paint(&cwd, &format!("{BOLD}{}", CYAN)),
            branch,
            status_dot
        )
    } else {
        format!(
            "{} {}{} {} ",
            paint(&cwd, &format!("{BOLD}{}", CYAN)),
            branch,
            snap_badge,
            status_dot
        )
    }
}
