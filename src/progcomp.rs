//! Completion that the user programs: `complete`, `compgen` and `compopt`, and
//! what Tab does with them.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::complete::{files, CompletionResult};
use crate::pattern::Pattern;
use crate::shell::Shell;

/// The rules for every command, by its name. `-D`, `-E` and `-I` are the ones
/// for any other command, for an empty line and for the first word.
#[derive(Debug, Clone, Default)]
pub struct Completions {
    specs: Rc<BTreeMap<String, Spec>>,
    /// The options of the completion that is being made, for `compopt`.
    running: Option<BTreeSet<&'static str>>,
}

/// How to complete the arguments of one command.
#[derive(Debug, Clone, Default)]
struct Spec {
    options: BTreeSet<&'static str>,
    actions: Vec<&'static str>,
    glob: Option<String>,
    words: Option<String>,
    prefix: Option<String>,
    suffix: Option<String>,
    filter: Option<String>,
    command: Option<String>,
    function: Option<String>,
}

const OPTIONS: &[&str] = &[
    "bashdefault",
    "default",
    "dirnames",
    "filenames",
    "fullquote",
    "noquote",
    "nosort",
    "nospace",
    "plusdirs",
];

/// The actions of `-A`, with the letters that some of them have.
const ACTIONS: &[(&str, char)] = &[
    ("alias", 'a'),
    ("arrayvar", ' '),
    ("binding", ' '),
    ("builtin", 'b'),
    ("command", 'c'),
    ("directory", 'd'),
    ("disabled", ' '),
    ("enabled", ' '),
    ("export", 'e'),
    ("file", 'f'),
    ("function", ' '),
    ("group", 'g'),
    ("helptopic", ' '),
    ("hostname", ' '),
    ("job", 'j'),
    ("keyword", 'k'),
    ("running", ' '),
    ("service", 's'),
    ("setopt", ' '),
    ("shopt", ' '),
    ("signal", ' '),
    ("stopped", ' '),
    ("user", 'u'),
    ("variable", 'v'),
];

const KEYWORDS: &[&str] = &[
    "if", "then", "elif", "else", "end", "fi", "match", "case", "esac", "for", "select", "while",
    "until", "do", "done", "in", "try", "catch", "fn", "function", "time", "coproc", "{", "}", "!",
    "[[", "]]",
];

/// What separates the words of `COMP_WORDS`, unless `COMP_WORDBREAKS` is set.
pub const WORD_BREAKS: &str = " \t\n\"'><=;|&(:";

/// Status of a function that changed the rules: they are looked up again.
const AGAIN: i32 = 124;

/// What a completion is about, as functions see it.
struct Request<'a> {
    command: &'a str,
    /// The word up to the cursor, and the word in front of it.
    word: &'a str,
    before: &'a str,
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

impl Spec {
    /// The options as `complete` takes them.
    fn command_line(&self) -> String {
        let mut out = String::new();
        for option in &self.options {
            out.push_str(&format!(" -o {option}"));
        }
        for action in &self.actions {
            match ACTIONS.iter().find(|(name, _)| name == action) {
                Some((_, letter)) if *letter != ' ' => out.push_str(&format!(" -{letter}")),
                _ => out.push_str(&format!(" -A {action}")),
            }
        }
        for (letter, value) in [
            ('G', &self.glob),
            ('W', &self.words),
            ('P', &self.prefix),
            ('S', &self.suffix),
            ('X', &self.filter),
            ('C', &self.command),
        ] {
            if let Some(value) = value {
                out.push_str(&format!(" -{letter} {}", quoted(value)));
            }
        }
        if let Some(function) = &self.function {
            out.push_str(&format!(" -F {function}"));
        }
        out
    }

    /// Are the results names of files?
    fn gives_files(&self) -> bool {
        self.glob.is_some()
            || self
                .actions
                .iter()
                .any(|a| matches!(*a, "file" | "directory"))
    }
}

/// The options that `complete` and `compgen` share, and what comes after them.
#[derive(Default)]
struct Parsed {
    spec: Spec,
    print: bool,
    remove: bool,
    /// `-D`, `-E` and `-I`.
    special: Vec<String>,
    names: Vec<String>,
}

fn parse(args: &[String]) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    let spec = &mut parsed.spec;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let letters = arg.strip_prefix('-').unwrap_or_default();
        if letters.is_empty() {
            parsed.names.push(arg.clone());
            continue;
        }
        if letters == "-" {
            break;
        }
        for (i, letter) in letters.char_indices() {
            if let Some((name, _)) = ACTIONS.iter().find(|(_, l)| *l == letter) {
                spec.actions.push(name);
                continue;
            }
            match letter {
                'p' => parsed.print = true,
                'r' => parsed.remove = true,
                'D' | 'E' | 'I' => parsed.special.push(format!("-{letter}")),
                'o' | 'A' | 'G' | 'W' | 'F' | 'C' | 'X' | 'P' | 'S' => {
                    let glued = &letters[i + 1..];
                    let value = match glued {
                        "" => rest.next().cloned(),
                        glued => Some(glued.to_string()),
                    };
                    let Some(value) = value else {
                        return Err(format!("-{letter} needs a value"));
                    };
                    match letter {
                        'o' => {
                            let known = OPTIONS.iter().find(|o| **o == value);
                            let known = known.ok_or(format!("{value}: no such option"))?;
                            spec.options.insert(known);
                        }
                        'A' => {
                            let known = ACTIONS.iter().find(|(name, _)| *name == value);
                            let known = known.ok_or(format!("{value}: no such action"))?;
                            spec.actions.push(known.0);
                        }
                        'G' => spec.glob = Some(value),
                        'W' => spec.words = Some(value),
                        'F' => spec.function = Some(value),
                        'C' => spec.command = Some(value),
                        'X' => spec.filter = Some(value),
                        'P' => spec.prefix = Some(value),
                        _ => spec.suffix = Some(value),
                    }
                    break;
                }
                _ => return Err(format!("unknown option '-{letter}'")),
            }
        }
    }
    parsed.names.extend(rest.cloned());
    Ok(parsed)
}

/// `complete`: say how the arguments of a command are completed.
pub fn complete(shell: &mut Shell, args: &[String]) -> i32 {
    let Parsed {
        spec,
        print,
        remove,
        special,
        names,
    } = match parse(args) {
        Ok(parsed) => parsed,
        Err(e) => {
            errln!("intentshell: complete: {e}");
            errln!(
                "usage: complete [-abcdefgjksuv] [-o OPTION] [-A ACTION] [-W WORDS] [-F FUNCTION]"
            );
            errln!("         [-C COMMAND] [-G PATTERN] [-X PATTERN] [-P PREFIX] [-S SUFFIX] [-DEI] NAME ...");
            errln!("       complete -p | -r [-DEI] [NAME ...]");
            return 2;
        }
    };
    // `-D` and the like take the place of names.
    let names = if special.is_empty() { names } else { special };
    let specs = Rc::make_mut(&mut shell.completions.specs);
    let print = print || args.is_empty();
    if !print && !remove {
        if names.is_empty() {
            errln!("intentshell: complete: which command is this for?");
            return 2;
        }
        for name in names {
            specs.insert(name, spec.clone());
        }
        return 0;
    }
    if remove && names.is_empty() {
        specs.clear();
        return 0;
    }
    let names = match names.is_empty() {
        true => specs.keys().cloned().collect(),
        false => names,
    };
    let mut status = 0;
    for name in names {
        let found = match remove {
            true => specs.remove(&name),
            false => specs.get(&name).cloned(),
        };
        match found {
            Some(spec) if !remove => outln!("complete{} {name}", spec.command_line()),
            Some(_) => {}
            None => {
                errln!("intentshell: complete: {name}: no completion is set");
                status = 1;
            }
        }
    }
    status
}

/// `compgen`: print what a completion gives for a word.
pub fn compgen(shell: &mut Shell, args: &[String]) -> i32 {
    let parsed = match parse(args) {
        Ok(p) if p.print || p.remove || !p.special.is_empty() => {
            Err("-p, -r, -D, -E and -I are for `complete`".to_string())
        }
        parsed => parsed,
    };
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(e) => {
            errln!("intentshell: compgen: {e}");
            errln!("usage: compgen [options of `complete`] [WORD]");
            return 2;
        }
    };
    let word = parsed.names.first().map_or("", String::as_str);
    let request = Request {
        command: "compgen",
        word,
        before: "",
    };
    let (mut found, _) = generate(shell, &parsed.spec, &request);
    if found.is_empty() {
        found = fall_back(&parsed.spec.options, word);
    }
    for text in &found {
        outln!("{text}");
    }
    i32::from(found.is_empty())
}

/// `compopt`: change the options of the completion that is being made, or of
/// the ones for the commands that are named.
pub fn compopt(shell: &mut Shell, args: &[String]) -> i32 {
    let mut changes: Vec<(bool, &'static str)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-o" | "+o" => {
                let value = rest.next().map_or("", String::as_str);
                let Some(known) = OPTIONS.iter().find(|o| **o == value) else {
                    errln!("intentshell: compopt: '{value}': no such option");
                    return 2;
                };
                changes.push((arg == "-o", known));
            }
            "--" => {}
            _ if arg.starts_with('-') && !matches!(arg.as_str(), "-D" | "-E" | "-I") => {
                errln!("intentshell: compopt: unknown option '{arg}'");
                errln!("usage: compopt [-o|+o OPTION] [-DEI] [NAME ...]");
                return 2;
            }
            _ => names.push(arg.clone()),
        }
    }
    let change = |options: &mut BTreeSet<&'static str>| {
        for (on, option) in &changes {
            if *on {
                options.insert(option);
            } else {
                options.remove(option);
            }
        }
    };
    let print = |options: &BTreeSet<&'static str>, name: &str| {
        let sign = |o: &&str| if options.contains(*o) { '-' } else { '+' };
        let all: Vec<String> = OPTIONS
            .iter()
            .map(|o| format!("{}o {o}", sign(o)))
            .collect();
        outln!("compopt {}{name}", all.join(" "));
    };
    if names.is_empty() {
        let Some(running) = &mut shell.completions.running else {
            errln!("intentshell: compopt: no completion is being made");
            return 1;
        };
        change(running);
        if changes.is_empty() {
            print(running, "");
        }
        return 0;
    }
    let mut status = 0;
    let specs = Rc::make_mut(&mut shell.completions.specs);
    for name in names {
        match specs.get_mut(&name) {
            Some(spec) if changes.is_empty() => print(&spec.options, &format!(" {name}")),
            Some(spec) => change(&mut spec.options),
            None => {
                errln!("intentshell: compopt: {name}: no completion is set");
                status = 1;
            }
        }
    }
    status
}

impl Completions {
    /// Commands that set all of them again.
    pub fn commands(&self) -> String {
        let one = |(name, spec): (&String, &Spec)| {
            let name = match name.as_str() {
                "-D" | "-E" | "-I" => name.clone(),
                _ => format!("-- {}", quoted(name)),
            };
            format!("complete{} {name}\n", spec.command_line())
        };
        self.specs.iter().map(one).collect()
    }
}

// ---- what the options of a rule stand for -----------------------------------

/// Everything `spec` gives, and the status of its function.
fn generate(shell: &mut Shell, spec: &Spec, request: &Request) -> (Vec<String>, i32) {
    let word = unquoted(request.word);
    let mut found: Vec<String> = Vec::new();
    for action in &spec.actions {
        found.extend(action_words(shell, action, &word));
    }
    if let Some(glob) = &spec.glob {
        found.extend(crate::expand::expand_glob(shell, glob));
    }
    if let Some(words) = &spec.words {
        let words = expand_list(shell, words);
        found.extend(words.into_iter().filter(|w| w.starts_with(&word)));
    }
    let mut status = 0;
    if let Some(function) = &spec.function {
        let args = [request.command, request.word, request.before].map(str::to_string);
        shell.unset_var("COMPREPLY");
        // It is no variable of the function, wherever that is set.
        shell.globals.insert("COMPREPLY".to_string());
        match quietly(shell, |shell| {
            crate::exec::run_function(shell, function, &args)
        }) {
            Some(code) => status = code,
            None => errln!("intentshell: completion: there is no function {function}"),
        }
        let reply = match shell.get_list("COMPREPLY") {
            Some(list) => list.to_vec(),
            None => shell.get_var("COMPREPLY").into_iter().collect(),
        };
        // Without `set -o sh`, `($(compgen ...))` is one item with all lines.
        for item in reply {
            match item.contains('\n') {
                true => found.extend(item.lines().map(str::to_string)),
                false => found.push(item),
            }
        }
        shell.unset_var("COMPREPLY");
    }
    if let Some(command) = &spec.command {
        let mut line = String::new();
        for name in ["COMP_LINE", "COMP_POINT", "COMP_KEY", "COMP_TYPE"] {
            if let Some(value) = shell.get_var(name) {
                line.push_str(&format!("{name}={} ", quoted(&value)));
            }
        }
        line.push_str(command);
        for arg in [request.command, request.word, request.before] {
            line.push(' ');
            line.push_str(&quoted(arg));
        }
        let output = quietly(shell, |shell| {
            crate::exec::capture_command_output(shell, &line)
        });
        found.extend(output.lines().filter(|l| !l.is_empty()).map(str::to_string));
    }
    if let Some(filter) = &spec.filter {
        let (keep, pattern) = match filter.strip_prefix('!') {
            Some(pattern) => (true, pattern),
            None => (false, filter.as_str()),
        };
        let pattern = with_word(pattern, &word);
        let pattern = Pattern::new(&pattern).ignoring_case(shell.shopt.is_on("nocasematch"));
        found.retain(|text| pattern.matches(text) == keep);
    }
    if spec.prefix.is_some() || spec.suffix.is_some() {
        let prefix = spec.prefix.as_deref().unwrap_or_default();
        let suffix = spec.suffix.as_deref().unwrap_or_default();
        for text in &mut found {
            *text = format!("{prefix}{text}{suffix}");
        }
    }
    if spec.options.contains("plusdirs") {
        found.extend(action_words(shell, "directory", &word));
    }
    (found, status)
}

/// What is offered when a rule gives nothing.
fn fall_back(options: &BTreeSet<&'static str>, word: &str) -> Vec<String> {
    let word = unquoted(word);
    let dirs = options.contains("dirnames");
    let found: Vec<String> = files(&word, false)
        .into_iter()
        .filter(|(_, is_dir)| *is_dir || !dirs)
        .map(|(name, _)| name)
        .collect();
    if dirs || options.contains("default") {
        return found;
    }
    Vec::new()
}

/// Run something of the user's for a completion, without a trace of it in
/// `$?` or in the function that is running.
pub(crate) fn quietly<T>(shell: &mut Shell, run: impl FnOnce(&mut Shell) -> T) -> T {
    let status = shell.last_status;
    let signals = (shell.return_signal.take(), shell.should_exit.take());
    shell.unchecked += 1;
    let result = run(shell);
    shell.unchecked -= 1;
    (shell.return_signal, shell.should_exit) = signals;
    shell.fail_signal = None;
    shell.last_status = status;
    result
}

/// `&` in the pattern of `-X` is the word that is completed.
fn with_word(pattern: &str, word: &str) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('&') => out.push('&'),
                Some(next) => out.extend(['\\', next]),
                None => out.push(c),
            },
            '&' => out.push_str(&crate::pattern::escape(word)),
            _ => out.push(c),
        }
    }
    out
}

/// `word` without its quotes, also when the last one is still missing.
fn unquoted(word: &str) -> String {
    let mut out = String::new();
    let mut quote = None;
    let mut chars = word.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if q == c => quote = None,
            (None | Some('"'), '\\') if !cfg!(windows) => out.extend(chars.next()),
            _ => out.push(c),
        }
    }
    out
}

/// The words of `-W`: split first, then with variables, `$(...)` and quotes
/// replaced, and what those give split too.
fn expand_list(shell: &mut Shell, list: &str) -> Vec<String> {
    let separators = shell.get_var("IFS").unwrap_or(" \t\n".to_string());
    let outer = (shell.options.sh, shell.noglob);
    (shell.options.sh, shell.noglob) = (true, true);
    let mut words = Vec::new();
    for piece in split_list(list, &separators) {
        if !piece.contains(['$', '`', '"', '\'', '\\', '~', '{']) {
            words.push(piece);
            continue;
        }
        let command = format!(": {}", guarded(&piece));
        let parsed = crate::parser::parse_script(&command).ok();
        let args = parsed.as_ref().and_then(crate::ast::Script::only_args);
        match args {
            Some(args) => words.extend(crate::expand::expand_words(shell, args)),
            None => words.push(piece),
        }
    }
    (shell.options.sh, shell.noglob) = outer;
    shell.expand_failed = false;
    words
}

/// Where the quoted or substituted text that starts at `i` ends, or `i + 1` if
/// a plain character is there.
fn span(text: &[char], i: usize) -> usize {
    let close = match (text[i], text.get(i + 1)) {
        ('\\', Some(_)) => return i + 2,
        ('$', Some('(')) => ')',
        ('$', Some('{')) => '}',
        (c @ ('"' | '\'' | '`'), _) => c,
        _ => return i + 1,
    };
    let mut at = if text[i] == '$' { i + 2 } else { i + 1 };
    while at < text.len() {
        if text[at] == close {
            return at + 1;
        }
        at = match (close, text[at]) {
            ('\'', _) => at + 1,
            ('"' | '`', c) if !matches!(c, '\\' | '$') => at + 1,
            // `$( ( a ) )`
            (')', '(') => {
                let mut depth = 1;
                let mut end = at + 1;
                while end < text.len() && depth > 0 {
                    match text[end] {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    end = if matches!(text[end], '(' | ')') {
                        end + 1
                    } else {
                        span(text, end)
                    };
                }
                end
            }
            _ => span(text, at),
        };
    }
    text.len()
}

fn split_list(list: &str, separators: &str) -> Vec<String> {
    let text: Vec<char> = list.chars().collect();
    let mut pieces = Vec::new();
    let mut piece = String::new();
    let mut i = 0;
    while i < text.len() {
        if separators.contains(text[i]) {
            if !piece.is_empty() {
                pieces.push(std::mem::take(&mut piece));
            }
            i += 1;
            continue;
        }
        let end = span(&text, i).min(text.len());
        piece.extend(&text[i..end]);
        i = end;
    }
    if !piece.is_empty() {
        pieces.push(piece);
    }
    pieces
}

/// `piece` with quotes around the characters that end a word of a command.
fn guarded(piece: &str) -> String {
    let text: Vec<char> = piece.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < text.len() {
        let end = span(&text, i).min(text.len());
        if end == i + 1 && ";|&<>()#[] \t\n".contains(text[i]) {
            out.push_str(&format!("'{}'", text[i]));
        } else {
            out.extend(&text[i..end]);
        }
        i = end;
    }
    out
}

/// The names that an action of `-A` stands for, if they start with `word`.
fn action_words(shell: &mut Shell, action: &str, word: &str) -> Vec<String> {
    let texts = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let builtins = crate::builtins::all_builtins();
    let of_jobs = |running: Option<bool>| {
        let jobs = shell.jobs.iter();
        let jobs = jobs.filter(|j| running != Some(j.stopped));
        let names = jobs.filter_map(|j| j.command.split_whitespace().next());
        names.map(str::to_string).collect::<Vec<_>>()
    };
    let mut names: Vec<String> = match action {
        "file" => return files(word, false).into_iter().map(|(n, _)| n).collect(),
        "directory" => {
            let dirs = files(word, false).into_iter().filter(|(_, is_dir)| *is_dir);
            return dirs.map(|(n, _)| n).collect();
        }
        "command" => {
            let mut names = crate::complete::commands(shell, word);
            names.extend(texts(KEYWORDS));
            names.into_iter().collect()
        }
        "variable" => return shell.names_with(word),
        "alias" => shell.aliases.keys().cloned().collect(),
        "arrayvar" => shell.lists.keys().cloned().collect(),
        "binding" => crate::keys::names().map(str::to_string).collect(),
        "builtin" | "helptopic" => texts(builtins),
        "disabled" => shell.disabled.iter().cloned().collect(),
        "enabled" => {
            let on = builtins.iter().filter(|b| !shell.disabled.contains(**b));
            on.map(|b| b.to_string()).collect()
        }
        "export" => std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .collect(),
        "function" => shell.functions.keys().cloned().collect(),
        "group" => first_fields("/etc/group", ':'),
        "user" => first_fields("/etc/passwd", ':'),
        "service" => first_fields("/etc/services", ' '),
        "hostname" => hosts(shell),
        "job" => of_jobs(None),
        "running" => of_jobs(Some(true)),
        "stopped" => of_jobs(Some(false)),
        "keyword" => texts(KEYWORDS),
        "setopt" => crate::builtins::option_names(shell),
        "shopt" => crate::shopt::names().map(str::to_string).collect(),
        "signal" => crate::shellcmds::SIGNALS
            .iter()
            .map(|s| format!("SIG{s}"))
            .collect(),
        _ => Vec::new(),
    };
    names.retain(|n| n.starts_with(word));
    names.sort();
    names.dedup();
    names
}

/// The first field of each line of a system file, if there is one here.
fn first_fields(file: &str, separator: char) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split([separator, '\t']).next())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// The names in the hosts file.
fn hosts(shell: &Shell) -> Vec<String> {
    let file = shell.get_var("HOSTFILE").unwrap_or("/etc/hosts".into());
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines()
        .filter_map(|line| line.split('#').next())
        .flat_map(|line| line.split_whitespace().skip(1))
        .map(str::to_string)
        .collect()
}

// ---- Tab ---------------------------------------------------------------------

/// The command around the cursor, cut into words.
struct Cut {
    /// Where the command starts in the line, and its text.
    start: usize,
    line: String,
    words: Vec<(usize, String)>,
    /// Which word the cursor is in, and where the text to replace starts.
    current: usize,
    from: usize,
    /// The quote that is open at the cursor.
    quote: Option<char>,
}

/// Find the command and the word at byte `cursor` of `line`.
fn cut(line: &str, cursor: usize, breaks: &str) -> Cut {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut start = 0;
    let mut end = line.len();
    let mut quote: Option<(char, usize)> = None;
    let mut words: Vec<(usize, String)> = Vec::new();
    // Is the last word still growing, and is it one of separators?
    let mut open: Option<bool> = None;
    let mut i = 0;
    let mut quote_at_cursor = None;
    let mut push = |words: &mut Vec<(usize, String)>, at: usize, c: char, breaks: bool| {
        match (open, words.last_mut()) {
            (Some(kind), Some((_, word))) if kind == breaks => word.push(c),
            _ => words.push((at, c.to_string())),
        }
        open = Some(breaks);
    };
    let mut closed = false;
    while i < chars.len() {
        let (at, c) = chars[i];
        if at == cursor {
            quote_at_cursor = quote;
        }
        if closed {
            // White space ends whatever came before it.
            closed = false;
            words.push((at, String::new()));
        }
        i += 1;
        if let Some((q, _)) = quote {
            push(&mut words, at, c, false);
            if q == c {
                quote = None;
            } else if c == '\\' && q == '"' && !cfg!(windows) {
                if let Some((at, next)) = chars.get(i) {
                    push(&mut words, *at, *next, false);
                    i += 1;
                }
            }
            continue;
        }
        let before = at.checked_sub(1).and_then(|b| line.as_bytes().get(b));
        let after = chars.get(i).map(|(_, c)| *c);
        let separates = match c {
            ';' | '\n' | '`' => true,
            '|' => true,
            '&' => !matches!(before, Some(b'>' | b'<')) && after != Some('>'),
            '(' => !matches!(before, Some(b'=')),
            _ => false,
        };
        match c {
            _ if separates && at < cursor => {
                words.clear();
                start = at + 1;
            }
            _ if separates => {
                end = at;
                break;
            }
            '"' | '\'' => {
                quote = Some((c, at));
                push(&mut words, at, c, false);
            }
            '\\' if !cfg!(windows) => {
                push(&mut words, at, c, false);
                if let Some((at, next)) = chars.get(i) {
                    push(&mut words, *at, *next, false);
                    i += 1;
                }
            }
            c if c.is_whitespace() => {
                if words.last().is_some_and(|(_, w)| !w.is_empty()) {
                    closed = true;
                } else if let Some((at, _)) = words.last_mut() {
                    *at += c.len_utf8();
                } else {
                    start = at + c.len_utf8();
                }
            }
            _ => push(&mut words, at, c, breaks.contains(c)),
        }
    }
    if cursor >= line.len() {
        quote_at_cursor = quote;
    }
    words.retain(|(_, w)| !w.is_empty());
    if let Some((at, _)) = words.first() {
        start = *at;
    }
    // Words such as `if` and assignments stand in front of the command.
    let assigns = |w: &str| {
        w.split_once('=')
            .is_some_and(|(n, _)| crate::parser::is_valid_ident(n))
    };
    while words.len() > 1 && words[1].0 <= cursor {
        let word = words[0].1.as_str();
        let glued =
            words.get(1).is_some_and(|(_, w)| w == "=") && words[1].0 == words[0].0 + word.len();
        let skipped = match word {
            "if" | "then" | "elif" | "else" | "while" | "until" | "do" | "try" | "time" | "!"
            | "{" => 1,
            _ if assigns(word) => 1,
            _ if glued && crate::parser::is_valid_ident(word) => {
                // `A=b command`: up to the next white space.
                let mut n = 1;
                while n < words.len() && words[n].0 == words[n - 1].0 + words[n - 1].1.len() {
                    n += 1;
                }
                n
            }
            _ => break,
        };
        if skipped >= words.len() && words.last().map_or(0, |(at, w)| at + w.len()) >= cursor {
            break;
        }
        words.drain(..skipped);
        start = words.first().map_or(cursor, |(at, _)| *at);
    }
    let at = words
        .iter()
        .position(|(at, w)| *at <= cursor && cursor <= at + w.len());
    // Between two words the later one is meant.
    let at = match at {
        Some(at) if words.get(at + 1).is_some_and(|(next, _)| *next == cursor) => Some(at + 1),
        at => at,
    };
    let current = at.unwrap_or_else(|| {
        let at = words.iter().filter(|(at, _)| *at < cursor).count();
        words.insert(at, (cursor, String::new()));
        at
    });
    let (word_at, word) = &words[current];
    let separators = !word.is_empty() && word.chars().all(|c| breaks.contains(c));
    let from = match quote_at_cursor {
        Some((_, at)) if at == *word_at => at + 1,
        // After `=` a new word begins.
        _ if separators && !word.starts_with(['"', '\'']) => cursor,
        _ => *word_at,
    };
    let start = start.min(cursor);
    Cut {
        start,
        line: line[start..end.max(cursor)].to_string(),
        current,
        from,
        quote: quote_at_cursor.map(|(q, _)| q),
        words,
    }
}

/// What Tab does at byte `cursor` of `line`: ask the rules of `complete`, and
/// where there are none, `ish` itself.
pub fn tab(shell: &mut Shell, line: &str, cursor: usize) -> CompletionResult {
    if shell.completions.specs.is_empty() {
        return crate::complete::complete(shell, line, cursor);
    }
    let breaks = shell.get_var("COMP_WORDBREAKS").unwrap_or_default();
    let cut = cut(line, cursor, &breaks);
    // A function that loads rules as they are needed asks for another look.
    for _ in 0..16 {
        let command = cut.words.first().map_or("", |(_, w)| w).to_string();
        let first = cut.current == 0;
        let empty = first && command.is_empty();
        let Some((name, spec)) = find_spec(shell, &command, first, empty) else {
            break;
        };
        let word = line[cut.from..cursor].to_string();
        let before = match cut.current {
            0 => String::new(),
            n => cut.words[n - 1].1.clone(),
        };
        let point = line[cut.start..cursor].chars().count();
        shell.set_var("COMP_LINE", &cut.line);
        shell.set_var("COMP_POINT", &point.to_string());
        shell.set_var("COMP_KEY", "9");
        shell.set_var("COMP_TYPE", "9");
        shell.set_var("COMP_CWORD", &cut.current.to_string());
        let words = cut.words.iter().map(|(_, w)| w.clone()).collect();
        shell.set_list("COMP_WORDS", words);
        shell.completions.running = Some(spec.options.clone());
        let request = Request {
            command: &name,
            word: &word,
            before: &before,
        };
        let (found, status) = generate(shell, &spec, &request);
        let options = shell.completions.running.take().unwrap_or_default();
        for name in [
            "COMP_LINE",
            "COMP_POINT",
            "COMP_KEY",
            "COMP_TYPE",
            "COMP_CWORD",
            "COMP_WORDS",
        ] {
            shell.unset_var(name);
        }
        if status == AGAIN {
            continue;
        }
        let mut names = options.contains("filenames") || spec.gives_files();
        let mut found = found;
        if found.is_empty() {
            found = fall_back(&options, &word);
            names = true;
            if found.is_empty() && options.contains("bashdefault") {
                break;
            }
        }
        return finish(line, cursor, &cut, found, &options, names);
    }
    crate::complete::complete(shell, line, cursor)
}

/// The rule for `command` and the name it was found by.
fn find_spec(shell: &Shell, command: &str, first: bool, empty: bool) -> Option<(String, Spec)> {
    let specs = &shell.completions.specs;
    let named = |name: &str| specs.get(name).cloned();
    if empty {
        return Some((String::new(), named("-E").or_else(|| named("-I"))?));
    }
    if first {
        return Some((command.to_string(), named("-I")?));
    }
    let command = unquoted(command);
    let base = command.rsplit('/').next().unwrap_or_default();
    // What an alias stands for, if it has no rule of its own.
    let alias = shell.aliases.get(&command);
    let alias = alias.and_then(|text| text.split_whitespace().next());
    let found = [Some(command.as_str()), Some(base), alias]
        .into_iter()
        .flatten()
        .find_map(named);
    Some((command.clone(), found.or_else(|| named("-D"))?))
}

/// Put what was found into the line.
fn finish(
    line: &str,
    cursor: usize,
    cut: &Cut,
    mut found: Vec<String>,
    options: &BTreeSet<&'static str>,
    names: bool,
) -> CompletionResult {
    if !options.contains("nosort") {
        found.sort();
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|text| seen.insert(text.clone()));
    if names {
        for name in &mut found {
            let path = crate::expand::expand_tilde(name);
            if !name.ends_with('/') && std::path::Path::new(&path).is_dir() {
                name.push('/');
            }
        }
    }
    let single = found.len() == 1;
    let mut chosen = crate::complete::common_prefix(&found);
    // Never take away what was typed.
    if found.is_empty()
        || (!single && chosen.chars().count() < line[cut.from..cursor].chars().count())
    {
        return CompletionResult {
            replacement: line.to_string(),
            candidates: found,
        };
    }
    let quotes = names && !options.contains("noquote") || options.contains("fullquote");
    if quotes && cut.quote.is_none() {
        chosen = escaped(&chosen);
    }
    if single {
        let folder = names && chosen.ends_with('/');
        if let Some(quote) = cut.quote.filter(|_| !folder) {
            chosen.push(quote);
        }
        let spaced = line[cursor..].starts_with(' ');
        if !folder && !options.contains("nospace") && !spaced {
            chosen.push(' ');
        }
    }
    CompletionResult {
        replacement: format!("{}{chosen}{}", &line[..cut.from], &line[cursor..]),
        candidates: found,
    }
}

/// A file name as it is typed in a command.
fn escaped(name: &str) -> String {
    const SPECIAL: &str = " \t\n\"'`$&|;<>()*?[]#!{}";
    if cfg!(windows) {
        return match name.contains(|c| SPECIAL.contains(c)) {
            true => format!("'{name}'"),
            false => name.to_string(),
        };
    }
    let mut out = String::new();
    for c in name.chars() {
        if SPECIAL.contains(c) || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> (Vec<String>, usize, String) {
        let cursor = line.find('^').unwrap_or(line.len());
        let line = line.replace('^', "");
        let cut = cut(&line, cursor, WORD_BREAKS);
        let words = cut.words.into_iter().map(|(_, w)| w).collect();
        (words, cut.current, line[cut.from..cursor].to_string())
    }

    #[test]
    fn lines_are_cut_like_bash_does() {
        let case = |line: &str, all: &[&str], current: usize, word: &str| {
            let expected = all.iter().map(|w| w.to_string()).collect();
            assert_eq!(words(line), (expected, current, word.to_string()), "{line}");
        };
        case("git ch", &["git", "ch"], 1, "ch");
        case("git ", &["git", ""], 1, "");
        case("git c^h x", &["git", "ch", "x"], 1, "c");
        case("git ^ x", &["git", "", "x"], 1, "");
        case("a; b | git  ch", &["git", "ch"], 1, "ch");
        case("x --a=b", &["x", "--a", "=", "b"], 3, "b");
        case("x --a=", &["x", "--a", "="], 2, "");
        case("x h::", &["x", "h", "::"], 2, "");
        case("A=1 git ch", &["git", "ch"], 1, "ch");
        case("if git ch", &["git", "ch"], 1, "ch");
        case("x 'a b", &["x", "'a b"], 1, "a b");
        case("x \"a b\" c", &["x", "\"a b\"", "c"], 2, "c");
        case("echo $(git ch", &["git", "ch"], 1, "ch");
        case("é gü^x; y", &["é", "güx"], 1, "gü");
        case("", &[""], 0, "");
        case("cat 2>&1 fi", &["cat", "2", ">&", "1", "fi"], 4, "fi");
    }

    #[test]
    fn lists_are_split_with_their_quotes() {
        let split = |list: &str| split_list(list, " \t\n");
        assert_eq!(split("a  b\n c"), ["a", "b", "c"]);
        assert_eq!(split("'a b' c\\ d"), ["'a b'", "c\\ d"]);
        assert_eq!(
            split("$(x (y z) ')') ${a:-b c} \"$(d \"e f\")\""),
            ["$(x (y z) ')')", "${a:-b c}", "\"$(d \"e f\")\""]
        );
        assert_eq!(guarded("a;b$(c;d)"), "a';'b$(c;d)");
    }
}
