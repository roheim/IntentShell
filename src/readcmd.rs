//! The `read` builtin: options, taking the input, and splitting it into words.

use std::fs::File;
use std::io::{self, IsTerminal, Read};
use std::time::{Duration, Instant};

use crate::shell::Shell;
use crate::sys::{self, Ready, TypingMode};

/// The status when the time of `-t` is up, as in `bash`.
const TIMED_OUT: i32 = 142;
const INTERRUPTED: i32 = 130;

const USAGE: &str = "it has -a, -d, -e, -i, -n, -N, -p, -r, -s, -t and -u";

#[derive(Default)]
struct Options<'a> {
    raw: bool,
    silent: bool,
    editing: bool,
    /// Text to start with when editing.
    initial: Option<&'a str>,
    prompt: Option<&'a str>,
    list: Option<&'a str>,
    from: Option<u32>,
    timeout: Option<Duration>,
    /// Read at most this many characters.
    count: Option<usize>,
    /// Read all of `count`, also line ends, and do not split.
    exact: bool,
    /// The character that ends the input instead of a newline.
    delimiter: Option<char>,
}

fn parse(args: &[String]) -> Result<(Options<'_>, Vec<&str>), String> {
    let mut o = Options::default();
    let mut at = 0;
    while let Some(word) = args.get(at) {
        let Some(letters) = word.strip_prefix('-').filter(|l| !l.is_empty()) else {
            break;
        };
        at += 1;
        if letters == "-" {
            break;
        }
        // Letters can be written together, and a value right after its letter.
        for (i, letter) in letters.char_indices() {
            match letter {
                'r' => o.raw = true,
                's' => o.silent = true,
                'e' => o.editing = true,
                'a' | 'd' | 'i' | 'n' | 'N' | 'p' | 't' | 'u' => {
                    let rest = &letters[i + 1..];
                    let value = if rest.is_empty() {
                        at += 1;
                        args.get(at - 1)
                            .ok_or(format!("-{letter} needs a value"))?
                            .as_str()
                    } else {
                        rest
                    };
                    let number = || format!("-{letter}: '{value}' is not a number");
                    match letter {
                        'a' => o.list = Some(value),
                        'i' => o.initial = Some(value),
                        'p' => o.prompt = Some(value),
                        // As in `bash`, nothing stands for the character 0.
                        'd' => o.delimiter = Some(value.chars().next().unwrap_or('\0')),
                        'u' => o.from = Some(value.parse().map_err(|_| number())?),
                        't' => {
                            let seconds = value.parse::<f64>().ok();
                            let time = seconds.and_then(|s| Duration::try_from_secs_f64(s).ok());
                            o.timeout = Some(time.ok_or_else(number)?);
                        }
                        _ => {
                            o.count = Some(value.parse().map_err(|_| number())?);
                            o.exact = letter == 'N';
                        }
                    }
                    break;
                }
                _ => return Err(format!("unsupported option '-{letter}' ({USAGE})")),
            }
        }
    }
    let names: Vec<&str> = args[at.min(args.len())..]
        .iter()
        .map(String::as_str)
        .collect();
    match names
        .iter()
        .copied()
        .chain(o.list)
        .find(|n| !crate::parser::is_valid_ident(n))
    {
        Some(bad) => Err(format!("'{bad}' is not a name")),
        None => Ok((o, names)),
    }
}

pub fn read(shell: &mut Shell, args: &[String]) -> i32 {
    let (mut o, names) = match parse(args) {
        Ok(parsed) => parsed,
        Err(e) => {
            errln!("intentshell: read: {e}");
            return 2;
        }
    };
    // Without `set -o sh` backslashes are always kept as they are.
    o.raw |= !shell.options.sh;
    let _scope = match o.from.map(crate::ioctx::reading_from).transpose() {
        Ok(scope) => scope,
        Err(e) => {
            errln!("intentshell: read: {e}");
            return 1;
        }
    };
    let (text, status) = match take(shell, &o) {
        Ok(taken) => taken,
        Err(e) => {
            errln!("intentshell: read: {e}");
            return 1;
        }
    };
    // `-t 0` only asks whether there is something to read.
    if o.timeout != Some(Duration::ZERO) {
        assign(shell, &o, &names, &text);
    }
    status
}

/// Print the prompt and read the text, without what ended it.
fn take(shell: &mut Shell, o: &Options) -> io::Result<(String, i32)> {
    let prompt = o.prompt.unwrap_or("");
    let redirected = crate::ioctx::stdin_redirected();
    if o.editing && !redirected && io::stdin().is_terminal() {
        use crate::editor::{read_text, ReadResult};
        crate::ioctx::flush();
        return Ok(match read_text(shell, prompt, o.initial.unwrap_or("")) {
            ReadResult::Line(line) => (line, 0),
            ReadResult::Eof => (String::new(), 1),
            ReadResult::Interrupted => (String::new(), INTERRUPTED),
        });
    }
    if !prompt.is_empty() {
        out!("{prompt}");
        crate::ioctx::flush();
    }
    let mut input = match crate::ioctx::stdin_file()? {
        Some(file) => file,
        // The console of Windows gives whole lines in Unicode only this way.
        None if cfg!(windows) && !o.by_key() && !o.silent && o.timeout.is_none() => {
            return take_line(o.raw);
        }
        None => sys::standard_file(0)?,
    };
    if o.timeout == Some(Duration::ZERO) {
        let ready = sys::wait_readable(&input, o.timeout)? == Ready::Yes;
        return Ok((String::new(), i32::from(!ready)));
    }
    let mode = input
        .is_terminal()
        .then(|| TypingMode::enter(&input, !o.silent, o.by_key()))
        .flatten();
    let taken = take_characters(&mut input, o, mode.as_ref());
    let end = mode.is_some_and(TypingMode::leave);
    if end {
        // Ctrl+C ends a script, as it would without `read`.
        sys::end_by_interrupt();
    }
    taken
}

impl Options<'_> {
    /// Does the terminal have to hand over each key at once?
    fn by_key(&self) -> bool {
        self.count.is_some() || self.delimiter.is_some_and(|d| d != '\n')
    }
}

/// Whole lines, from a console.
fn take_line(raw: bool) -> io::Result<(String, i32)> {
    let mut text = String::new();
    loop {
        let mut line = String::new();
        let got = crate::ioctx::read_line(&mut line)?;
        let body = line.trim_end_matches(['\n', '\r']);
        let slashes = body.len() - body.trim_end_matches('\\').len();
        if got > 0 && !raw && slashes % 2 == 1 {
            text.push_str(&body[..body.len() - 1]);
            continue;
        }
        text.push_str(body);
        return Ok((text, i32::from(got == 0)));
    }
}

/// Read a character at a time, so that nothing after the end is taken away
/// from the command that reads next.
fn take_characters(
    input: &mut File,
    o: &Options,
    mode: Option<&TypingMode>,
) -> io::Result<(String, i32)> {
    let delimiter = o.delimiter.unwrap_or('\n');
    let deadline = o.timeout.map(|t| Instant::now() + t);
    let mut text = String::new();
    let mut count = 0;
    let mut escaping = false;
    let waits = deadline.is_some() || input.is_terminal();
    while o.count.map_or(true, |n| count < n) {
        let mut bytes = Vec::new();
        let c = loop {
            if waits {
                let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
                match sys::wait_readable(input, left)? {
                    Ready::Yes => {}
                    Ready::No => return Ok((text, TIMED_OUT)),
                    Ready::Interrupted => return Ok((text, INTERRUPTED)),
                }
            }
            let mut byte = [0u8];
            match input.read(&mut byte) {
                Ok(0) => {
                    text.push_str(&String::from_utf8_lossy(&bytes));
                    return Ok((text, 1));
                }
                Ok(_) => bytes.push(byte[0]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
            match std::str::from_utf8(&bytes) {
                Ok(s) => break s.chars().next(),
                // More of the same character follows.
                Err(e) if e.error_len().is_none() && bytes.len() < 4 => {}
                Err(_) => break Some(char::REPLACEMENT_CHARACTER),
            }
        };
        let mut c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        if let Some(mode) = mode {
            c = mode.typed(c);
        }
        if escaping {
            escaping = false;
            // An escaped line end continues the line.
            if c == '\n' {
                text.pop();
                continue;
            }
        } else if !o.exact && c == delimiter {
            if delimiter == '\n' && text.ends_with('\r') {
                text.pop();
            }
            return Ok((text, 0));
        } else if !o.raw && c == '\\' {
            escaping = true;
            text.push(c);
            continue;
        }
        if c != '\0' {
            text.push(c);
            count += 1;
        }
    }
    Ok((text, 0))
}

fn assign(shell: &mut Shell, o: &Options, names: &[&str], text: &str) {
    // Escaped characters are set aside, so that they do not separate.
    let (line, escaped) = match o.raw {
        true => (text.to_string(), Vec::new()),
        false => set_escaped_aside(text),
    };
    let line = line.as_str();
    let back = |text: &str| -> String {
        let place = |c: char| (c as usize).checked_sub(ASIDE).and_then(|i| escaped.get(i));
        text.chars()
            .map(|c| place(c).copied().unwrap_or(c))
            .collect()
    };
    let separators = shell.get_var("IFS").unwrap_or_else(|| " \t\n".to_string());
    // White space in `IFS` runs together; each other character separates.
    let blank = |c: char| separators.contains(c) && c.is_whitespace();
    let separator = |c: char| separators.contains(c);
    // The first field of `text`, and what follows its separator.
    let field = |text: &str| -> (usize, usize) {
        let Some(end) = text.find(separator) else {
            return (text.len(), text.len());
        };
        let mut after = text[end..].trim_start_matches(blank);
        if let Some(c) = after.chars().next().filter(|c| separator(*c) && !blank(*c)) {
            after = after[c.len_utf8()..].trim_start_matches(blank);
        }
        (end, text.len() - after.len())
    };
    if o.exact {
        // Without splitting, and with nothing for the other names.
        let (first, others) = names.split_first().unwrap_or((&"REPLY", &[]));
        match o.list {
            Some(name) => shell.set_list(name, vec![back(line)]),
            None => shell.set_var(first, &back(line)),
        }
        for name in others {
            shell.set_var(name, "");
        }
        return;
    }
    if let Some(name) = o.list {
        let mut rest = line.trim_matches(blank);
        let mut items = Vec::new();
        while !rest.is_empty() {
            let (end, next) = field(rest);
            items.push(back(&rest[..end]));
            rest = &rest[next..];
        }
        shell.set_list(name, items);
        return;
    }
    let Some((last, first)) = names.split_last() else {
        shell.set_var("REPLY", &back(line));
        return;
    };
    // One word for each name, and what is left of the line for the last.
    let mut rest = line.trim_matches(blank);
    for name in first {
        let (end, next) = field(rest);
        shell.set_var(name, &back(&rest[..end]));
        rest = &rest[next..];
    }
    // A separator that only ends the one field left is not part of it.
    let (end, next) = field(rest);
    if next == rest.len() {
        rest = &rest[..end];
    }
    shell.set_var(last, &back(rest));
}

/// Where `read` keeps escaped characters: private code points from here on.
const ASIDE: usize = 0xF_0000;

/// `line` with each `\c` as a private character, and what these stand for.
fn set_escaped_aside(line: &str) -> (String, Vec<char>) {
    let mut out = String::new();
    let mut escaped = Vec::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(c) = chars.next() else { break };
        match char::from_u32((ASIDE + escaped.len()) as u32).filter(|_| escaped.len() < 0xFFFE) {
            Some(place) => {
                escaped.push(c);
                out.push(place);
            }
            None => out.push(c),
        }
    }
    (out, escaped)
}
