//! `ish check FILE...`: find mistakes in a script without running it.
//!
//! The script is parsed and walked; none of it is executed, not even a
//! `$(...)`. One walk reports what is wrong on its own and collects facts
//! (functions, variables, calls) for the checks that need the whole script,
//! which run at the end. Files that the script reads with `source`, startup
//! files and modules are read for the names they define.
//!
//! A check belongs here only if correct scripts do not trigger it. When in
//! doubt, stay quiet: a comment `# check: ignore` is the last resort.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ansi::{paint, BOLD, DIM, RED, YELLOW};
use crate::ast::{
    Command, List, ParamOp, Pipeline, Redirect, RedirectKind, Script, SimpleCommand, Statement,
    StmtKind, Word, WordPart,
};
use crate::builtins::{all_builtins, is_builtin};
use crate::parser::{is_valid_ident, parse_script_to, ParseError};
use crate::shell::Shell;
use crate::test_expr::{BINARY, UNARY};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Fails, or does something other than what is written.
    Error,
    /// Probably not what was meant, or depends on the machine.
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Finding {
    /// Both count from 1; the column counts characters.
    pub line: usize,
    pub column: usize,
    pub severity: Severity,
    pub message: String,
    pub hint: Option<String>,
}

const IGNORE: &str = "# check: ignore";

/// Check the text of a script. `path` is where it came from, to find files it
/// sources; `norc` leaves out the startup files, as `ish --norc` does.
pub fn check_text(shell: &Shell, text: &str, path: Option<&Path>, norc: bool) -> Vec<Finding> {
    let mut w = Walker::new(shell, text, path);
    if !norc {
        w.read_startup_files();
    }
    w.shebang();
    w.script(text, 0, Ctx::default());
    w.finish();

    let lines: Vec<&str> = text.lines().collect();
    let ignored = |line: usize| {
        let has = |n: usize| lines.get(n).is_some_and(|l| l.contains(IGNORE));
        // On the line itself, or alone on the line above.
        has(line - 1) || (line > 1 && has(line - 2) && lines[line - 2].trim().starts_with('#'))
    };
    let mut out: Vec<Finding> = Vec::new();
    w.found.sort_by_key(|(at, ..)| *at);
    for (at, severity, message, hint) in w.found {
        let before = &text[..at];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        let f = Finding {
            line,
            column,
            severity,
            message,
            hint,
        };
        if !ignored(line) && !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// `ish check [--json] FILE...`. Status 0: nothing found, 1: something found,
/// 2: a file cannot be read, or wrong usage.
pub fn run(args: &[String], norc: bool) -> i32 {
    const USAGE: &str = "usage: ish check [--json] FILE... (- reads standard input)";
    let mut json = false;
    let mut files = Vec::new();
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            "-h" | "--help" => {
                outln!("{USAGE}");
                outln!("Finds mistakes in scripts without running them.");
                outln!("Exit status: 0 nothing found, 1 something found, 2 cannot check.");
                outln!("`{IGNORE}` on a line, or alone on the line above, silences it.");
                return 0;
            }
            _ if a.starts_with("--") => {
                errln!("intentshell: check: unknown option '{a}'\n{USAGE}");
                return 2;
            }
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        errln!("intentshell: check: no file given\n{USAGE}");
        errln!("To run a script that is called 'check', use: ish ./check");
        return 2;
    }
    let shell = Shell::new(false);
    let mut status = 0;
    let mut rows = Vec::new();
    for name in files {
        let (text, path) = if name == "-" {
            let mut bytes = Vec::new();
            let read = std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes);
            (read.and_then(|_| to_text(bytes)), None)
        } else {
            let read = std::fs::read(name).and_then(to_text);
            (read, Some(Path::new(name)))
        };
        let text = match text {
            Ok(t) => t,
            Err(e) => {
                errln!("intentshell: check: {name}: {e}");
                status = 2;
                continue;
            }
        };
        let found = check_text(&shell, &text, path, norc);
        if !found.is_empty() {
            status = status.max(1);
        }
        if json {
            for f in &found {
                let mut row = serde_json::json!({ "file": name });
                if let (Some(row), Ok(serde_json::Value::Object(f))) =
                    (row.as_object_mut(), serde_json::to_value(f))
                {
                    row.extend(f);
                }
                rows.push(row);
            }
        } else {
            print_findings(name, &text, &found);
        }
    }
    if json {
        outln!(
            "{}",
            serde_json::to_string_pretty(&rows).unwrap_or_default()
        );
    }
    status
}

fn to_text(bytes: Vec<u8>) -> std::io::Result<String> {
    String::from_utf8(bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "not a text file"))
}

fn print_findings(name: &str, text: &str, found: &[Finding]) {
    for f in found {
        let label = match f.severity {
            Severity::Error => paint("error", RED),
            Severity::Warning => paint("warning", YELLOW),
        };
        let place = paint(&format!("{name}:{}:{}:", f.line, f.column), BOLD);
        outln!("{place} {label}: {}", f.message);
        if let Some(line) = text.lines().nth(f.line - 1) {
            outln!("    {}", line.trim());
        }
        if let Some(hint) = &f.hint {
            outln!("    {}", paint(&format!("hint: {hint}"), DIM));
        }
    }
    let errors = found
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    if found.is_empty() {
        outln!("{name}: no mistakes found");
    } else {
        outln!(
            "{name}: {}, {}",
            count(errors, "error"),
            count(found.len() - errors, "warning")
        );
    }
}

/// Where the walker is.
#[derive(Clone, Copy, Default)]
struct Ctx {
    /// Index of the innermost function being defined.
    func: Option<usize>,
    in_loop: bool,
    /// Runs only in some cases, for example on another system.
    conditional: bool,
    /// Standard output is captured or goes into a pipe.
    captured: bool,
}

#[derive(Default)]
struct Function {
    name: String,
    params: Vec<String>,
    at: usize,
    /// Uses `$1`, `$@`, `$#` or `shift`, so it may take extra arguments.
    positional: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    List,
    /// Depends on another variable.
    Unknown,
}

struct Assign {
    name: String,
    kind: Kind,
    /// The value, when it has no expansions.
    literal: Option<String>,
    at: usize,
    func: Option<usize>,
    /// Meant for one command or one loop only.
    scoped: bool,
}

struct Read {
    name: String,
    at: usize,
    func: Option<usize>,
    /// Part of the new value of this variable, as in `n=$((n + 1))`.
    updates: Option<String>,
}

struct Call {
    name: String,
    raw: String,
    at: usize,
    ctx: Ctx,
    /// Number of arguments, if every one in `vars` is text. `None` if it
    /// depends on a pattern or on something else.
    args: Option<usize>,
    /// The second word, if it is plain text.
    next: Option<String>,
    /// The variable that an assignment in front of the command empties.
    empties: Option<String>,
    /// Arguments that are a plain `$name`.
    vars: Vec<(String, usize)>,
}

struct Walker<'a> {
    shell: &'a Shell,
    /// The whole file.
    text: &'a str,
    dir: Option<PathBuf>,
    /// Source being walked (the file or the inside of a `$(...)`) and its
    /// offset in the file.
    src: String,
    base: usize,
    found: Vec<(usize, Severity, String, Option<String>)>,

    functions: Vec<Function>,
    assigns: Vec<Assign>,
    reads: Vec<Read>,
    calls: Vec<Call>,
    /// `for x in $name`
    loops_over: Vec<(String, usize)>,
    /// Variables that the script expects to be unset sometimes.
    guarded: HashSet<String>,
    exported: HashSet<String>,
    /// Commands known from outside the script or looked up with `type`.
    commands: HashSet<String>,
    /// Variables set outside the script.
    outside: HashMap<String, Kind>,
    /// Some definitions could not be read, so unknown names prove nothing.
    opaque: bool,
    visited: HashSet<PathBuf>,
    /// The script turns on `set -o sh`, so variables are split and functions
    /// share them.
    sh: bool,
}

impl<'a> Walker<'a> {
    fn new(shell: &'a Shell, text: &'a str, path: Option<&Path>) -> Self {
        Walker {
            shell,
            text,
            dir: path.map(|p| p.parent().unwrap_or(Path::new("")).to_path_buf()),
            src: String::new(),
            base: 0,
            found: Vec::new(),
            functions: Vec::new(),
            assigns: Vec::new(),
            reads: Vec::new(),
            calls: Vec::new(),
            loops_over: Vec::new(),
            guarded: HashSet::new(),
            exported: HashSet::new(),
            commands: shell.aliases.keys().cloned().collect(),
            outside: HashMap::new(),
            opaque: false,
            visited: HashSet::new(),
            sh: shell.options.sh || turns_on_sh(text),
        }
    }

    fn report(&mut self, sev: Severity, at: usize, message: String, hint: Option<String>) {
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.found.push((at, sev, message, hint));
    }

    fn error(&mut self, at: usize, message: impl Into<String>, hint: &str) {
        let hint = (!hint.is_empty()).then(|| hint.to_string());
        self.report(Severity::Error, at, message.into(), hint);
    }

    fn warn(&mut self, at: usize, message: impl Into<String>, hint: &str) {
        let hint = (!hint.is_empty()).then(|| hint.to_string());
        self.report(Severity::Warning, at, message.into(), hint);
    }

    /// Offset in the file of `needle`, looking from `at` on.
    fn find(&self, at: usize, needle: &str) -> Option<usize> {
        let from = at.checked_sub(self.base)?;
        let i = self.src.get(from..)?.find(needle)?;
        Some(at + i)
    }

    /// Offset of `$name` or `${name`, looking from `at` on.
    fn find_var(&self, at: usize, name: &str) -> usize {
        let mut from = at;
        while let Some(i) = self.find(from, name) {
            let before = &self.src[..i - self.base];
            let after = self.src[i - self.base + name.len()..].chars().next();
            let whole = !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            if whole && (before.ends_with('$') || before.ends_with("${")) {
                return i - if before.ends_with('$') { 1 } else { 2 };
            }
            from = i + name.len();
        }
        self.find(at, name).unwrap_or(at)
    }

    // ---- names from outside the script -----------------------------------

    /// The startup files that a script run reads (see `crate::rc`).
    fn read_startup_files(&mut self) {
        let home = crate::sys::home_dir();
        let files = [
            self.shell
                .system_dir
                .as_ref()
                .map(|d| d.join("config.intentshell")),
            home.map(|h| h.join(".intentshellrc")),
            Some(self.shell.intentshell_home.join("config.intentshell")),
        ];
        for f in files.into_iter().flatten().filter(|f| f.is_file()) {
            self.read_definitions(&f);
        }
        for name in crate::modules::autoload_names(self.shell) {
            self.read_module(&name);
        }
    }

    /// Take over what another script defines, without reporting on it.
    fn read_definitions(&mut self, path: &Path) {
        let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if !self.visited.insert(key) {
            return;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            self.opaque = true;
            return;
        };
        let mut w = Walker::new(self.shell, &text, Some(path));
        w.visited = std::mem::take(&mut self.visited);
        w.script(&text, 0, Ctx::default());
        self.visited = std::mem::take(&mut w.visited);
        self.commands.extend(w.commands);
        self.commands
            .extend(w.functions.into_iter().map(|f| f.name));
        self.exported.extend(w.exported);
        self.outside.extend(w.outside);
        for a in w.assigns {
            let kind = match self.outside.get(&a.name) {
                Some(k) if *k != a.kind => Kind::Unknown,
                _ => a.kind,
            };
            self.outside.insert(a.name, kind);
        }
        self.opaque |= w.opaque;
    }

    fn read_module(&mut self, spec: &str) {
        let Ok((name, path)) = crate::modules::resolve(self.shell, spec) else {
            self.opaque = true;
            return;
        };
        if !crate::modules::is_native(&path) {
            return self.read_definitions(&path);
        }
        // Only an installed module is asked for its commands, as every start
        // of the shell does. A path in the script could be any program.
        let installed = crate::modules::find(self.shell, &name).is_some_and(|p| p == path);
        if !installed || crate::modules::too_open(&path) {
            self.opaque = true;
            return;
        }
        match crate::modules::native_manifest(&path) {
            Ok((_, commands)) => self.commands.extend(commands),
            Err(_) => self.opaque = true,
        }
    }

    /// `source FILE`. `$here/lib.ish` is looked up next to the script.
    fn read_sourced(&mut self, word: Option<&Word>) {
        let Some(word) = word else { return };
        let dir = self.dir.clone().unwrap_or_default();
        let literal = literal(word).map(|s| crate::expand::expand_tilde(&s));
        let candidates = match &literal {
            Some(s) => vec![PathBuf::from(s), dir.join(s)],
            None => {
                let raw = word.raw_approx();
                let tail = raw.trim_matches('"').rsplit('/').next().unwrap_or("");
                if tail.is_empty() || tail.contains(['$', '"', '\'', ')']) {
                    Vec::new()
                } else {
                    vec![dir.join(tail)]
                }
            }
        };
        match candidates.into_iter().find(|p| p.is_file()) {
            Some(p) => self.read_definitions(&p),
            None => self.opaque = true,
        }
    }

    // ---- the walk ----------------------------------------------------------

    fn shebang(&mut self) {
        let first = self.text.lines().next().unwrap_or("");
        let Some(line) = first.strip_prefix("#!") else {
            return;
        };
        let mut words = line.split_whitespace().map(|w| {
            let name = w.rsplit('/').next().unwrap_or(w);
            name.to_string()
        });
        let program = match words.next().as_deref() {
            Some("env") => words.find(|w| !w.starts_with('-')),
            other => other.map(String::from),
        };
        if let Some(p) = program {
            if matches!(p.as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish") {
                self.warn(
                    0,
                    format!("this script says it is for {p}, and ish is a different language"),
                    "for ish, start it with: #!/usr/bin/env ish, and with set -o sh for the rules of sh",
                );
            }
        }
    }

    /// Parse and walk `src`, which starts at `base` in the file.
    fn script(&mut self, src: &str, base: usize, ctx: Ctx) {
        let old = (std::mem::replace(&mut self.src, src.to_string()), self.base);
        self.base = base;
        match parse_script_to(src) {
            Ok((script, end)) => {
                self.intent_script(&script, src);
                self.body(&script.statements, ctx);
                if end < src.len() {
                    self.error(
                        base + end,
                        "')' without '(': the script ends here, and nothing after it runs",
                        "quote it if it is meant as text",
                    );
                }
            }
            Err(e) => self.syntax_error(&e, src),
        }
        (self.src, self.base) = old;
    }

    /// A script that begins with `?` is one single goal.
    fn intent_script(&mut self, script: &Script, src: &str) {
        if let [Statement {
            kind: StmtKind::Intent(goal),
            start,
            ..
        }] = script.statements.as_slice()
        {
            if src[*start..].trim().contains('\n') && !goal.is_empty() {
                self.error(
                    self.base + start,
                    "a script that starts with '?' is read as one goal, up to its last line",
                    "put a comment or another command first",
                );
            }
        }
    }

    fn syntax_error(&mut self, e: &ParseError, src: &str) {
        let at = e.at.min(src.len());
        let (before, after) = (&src[..at], &src[at..]);
        let line_before = before.rsplit('\n').next().unwrap_or("");
        let last_word = line_before.split_whitespace().last().unwrap_or("");
        let mut message = e.message.clone();
        let mut pos = at;
        let hint = if message.starts_with("unsupported expansion") {
            expansion_hint(after)
        } else if message.starts_with("expected filename") {
            pos = before.trim_end().len().saturating_sub(1);
            "a file name goes after > and <"
        } else if message == "unexpected '('" {
            if last_word.ends_with('=') {
                message = "there is a blank between the '=' and the list".into();
                "write NAME=(a b c)"
            } else {
                "quote ( and ) to use them as text"
            }
        } else if message == "expected command" {
            message = match after.chars().next() {
                Some('\n') | None => "a command is missing here".into(),
                Some(_) => {
                    let word: String = after.chars().take_while(|c| !c.is_whitespace()).collect();
                    format!("a command is missing before '{word}'")
                }
            };
            ""
        } else if message.contains("to close") {
            let block = message.rsplit('\'').nth(1).unwrap_or("").to_string();
            let closer = match block.as_str() {
                "case" => "esac",
                "[[" => "]]",
                "{" => "}",
                _ => "end",
            };
            message = format!("this '{block}' is never closed with '{closer}'");
            if src.lines().any(|l| l.contains("else if ")) {
                "'else if' opens another block that needs its own end; use elif"
            } else if block == "for" && !after.lines().next().unwrap_or("").contains(" do") {
                "on one line, 'do' has to come before the first command"
            } else {
                ""
            }
        } else if message.starts_with("expected 'PATTERN then'") {
            "separate patterns with commas and put 'then' after the last one"
        } else if message.starts_with("expected 'in'") {
            "write for NAME in ITEMS do ... end"
        } else if message.contains("quote") {
            "the quote before this one may be the one that is missing its end"
        } else if message.starts_with("unexpected") {
            "quote the value to use it as text"
        } else {
            ""
        };
        self.error(self.base + pos, message, hint);
    }

    /// The statements of one block.
    fn body(&mut self, stmts: &[Statement], ctx: Ctx) {
        let mut ended = None;
        for s in stmts {
            if let Some(word) = ended.take() {
                self.warn(
                    self.base + s.start,
                    format!("this never runs, because it comes after '{word}'"),
                    "",
                );
            }
            self.statement(s, ctx);
            ended = leaves(&s.kind, ctx);
        }
    }

    fn statement(&mut self, s: &Statement, ctx: Ctx) {
        self.kind(&s.kind, self.base + s.start, ctx);
    }

    fn kind(&mut self, kind: &StmtKind, at: usize, ctx: Ctx) {
        let looping = Ctx {
            in_loop: true,
            ..ctx
        };
        let branch = Ctx {
            conditional: true,
            ..ctx
        };
        match kind {
            StmtKind::Intent(_) => {}
            StmtKind::List(l) => self.list(l, ctx),
            StmtKind::If {
                condition,
                then_body,
                elif_branches,
                else_body,
            } => {
                self.list(condition, ctx);
                if then_body.is_empty() && elif_branches.is_empty() && else_body.is_none() {
                    self.warn(
                        at,
                        "this 'if' has nothing to run",
                        "put 'then' or a line break between the condition and the commands",
                    );
                }
                self.body(then_body, branch);
                for (cond, body) in elif_branches {
                    self.list(cond, ctx);
                    self.body(body, branch);
                }
                self.body(else_body.as_deref().unwrap_or(&[]), branch);
            }
            StmtKind::For {
                var,
                items,
                menu,
                body,
            } => {
                if *menu {
                    self.assign("REPLY", Kind::Text, None, at, ctx, false);
                }
                for w in items {
                    self.word(w, at, ctx, None);
                }
                if let [w] = items.as_slice() {
                    self.loop_item(w, at);
                }
                self.assign(var, Kind::Text, None, at, ctx, false);
                if let Some(a) = self.assigns.last_mut() {
                    // Its value is only of interest inside the loop.
                    a.scoped = true;
                }
                self.body(body, looping);
            }
            StmtKind::While {
                condition, body, ..
            } => {
                self.list(condition, looping);
                self.body(body, looping);
            }
            StmtKind::FnDef {
                name, params, body, ..
            } => {
                self.functions.push(Function {
                    name: name.clone(),
                    params: params.clone(),
                    at,
                    positional: false,
                });
                let inner = Ctx {
                    func: Some(self.functions.len() - 1),
                    ..Ctx::default()
                };
                self.body(body, inner);
            }
            StmtKind::Match {
                subject,
                arms,
                else_body,
            } => {
                self.word(subject, at, ctx, None);
                self.arms(arms, else_body.is_some(), at);
                for arm in arms {
                    for p in &arm.patterns {
                        self.word(p, at, ctx, None);
                    }
                    self.body(&arm.body, branch);
                }
                self.body(else_body.as_deref().unwrap_or(&[]), branch);
            }
            StmtKind::Try { body, catch_body } => {
                self.body(body, ctx);
                self.body(catch_body.as_deref().unwrap_or(&[]), ctx);
            }
            StmtKind::Arith(text) => self.arithmetic(text, at, ctx, None),
            StmtKind::ForArith {
                init,
                condition,
                step,
                body,
            } => {
                for text in [init, condition, step] {
                    if !text.trim().is_empty() {
                        self.arithmetic(text, at, ctx, None);
                    }
                }
                self.body(
                    body,
                    Ctx {
                        in_loop: true,
                        ..ctx
                    },
                );
            }
            StmtKind::Cond(expr) => {
                for w in expr.words() {
                    self.word(w, at, ctx, None);
                }
            }
            StmtKind::Return(word) => {
                if let Some(w) = word {
                    self.word(w, at, ctx, None);
                    self.status_number("return", w, at);
                }
            }
            StmtKind::Group(body) | StmtKind::Subshell(body) => self.body(body, ctx),
            StmtKind::Coproc { name, body } => {
                self.body(body, ctx);
                self.assign(name, Kind::List, None, at, ctx, false);
                self.assign(&format!("{name}_PID"), Kind::Text, None, at, ctx, false);
            }
            StmtKind::Break | StmtKind::Continue => {
                if !ctx.in_loop {
                    let word = if matches!(kind, StmtKind::Break) {
                        "break"
                    } else {
                        "continue"
                    };
                    self.warn(at, format!("'{word}' does nothing outside a loop"), "");
                }
            }
        }
    }

    fn status_number(&mut self, cmd: &str, word: &Word, at: usize) {
        if let Some(s) = literal(word).filter(|s| s.parse::<i32>().is_err()) {
            self.error(
                at,
                format!("'{cmd}' takes a number, and '{s}' is ignored"),
                "print text with echo",
            );
        }
    }

    /// `match` arms that an earlier one already covers.
    fn arms(&mut self, arms: &[crate::ast::MatchArm], has_else: bool, at: usize) {
        let mut seen: Vec<String> = Vec::new();
        let mut from = at;
        let mut covered = false;
        for arm in arms {
            for p in &arm.patterns {
                let raw = p.raw_approx();
                let pos = self.find(from, &raw).unwrap_or(from);
                from = pos;
                if covered || seen.contains(&raw) {
                    let why = if covered { "*" } else { raw.as_str() };
                    self.warn(
                        pos,
                        format!("'{raw}' is never reached: '{why}' above it already matches"),
                        "",
                    );
                }
                covered |= p.is_plain_literal() && raw == "*";
                seen.push(raw);
            }
            if let Some(s) = arm.body.first() {
                from = from.max(self.base + s.start);
            }
        }
        if covered && has_else {
            self.warn(
                at,
                "'else' is never reached: the pattern '*' matches everything",
                "",
            );
        }
    }

    fn list(&mut self, l: &List, ctx: Ctx) {
        self.pipeline(&l.first, ctx);
        let ctx = Ctx {
            conditional: true,
            ..ctx
        };
        for (_, p) in &l.rest {
            self.pipeline(p, ctx);
        }
    }

    fn pipeline(&mut self, p: &Pipeline, ctx: Ctx) {
        let last = p.commands.len() - 1;
        for (i, c) in p.commands.iter().enumerate() {
            let ctx = Ctx {
                captured: ctx.captured || i < last,
                ..ctx
            };
            match c {
                Command::Simple(c) => self.command(c, ctx),
                Command::Block {
                    kind,
                    redirects,
                    start,
                    ..
                } => {
                    self.kind(kind, self.base + start, ctx);
                    self.redirects(redirects, self.base + start, ctx);
                }
            }
        }
        for pair in p.commands.windows(2) {
            if let [Command::Simple(from), Command::Simple(filter)] = pair {
                self.table_filter(from, filter);
            }
        }
    }

    fn redirects(&mut self, redirects: &[Redirect], at: usize, ctx: Ctx) {
        let mut merged = false;
        let mut to_file = false;
        for r in redirects {
            if let Some(name) = &r.var {
                self.assign(name, Kind::Text, None, at, ctx, false);
                // It is given on by its number.
                self.read(name, at, ctx, None);
            }
            match r.kind {
                RedirectKind::StderrToOut => merged = !to_file,
                RedirectKind::StdoutTrunc | RedirectKind::StdoutAppend => {
                    // In a pipe or `$(...)` this is how to swap the two.
                    if merged && !ctx.captured {
                        let pos = self.find(at, "2>&1").unwrap_or(at);
                        self.warn(
                            pos,
                            "errors do not go to the file: '2>&1' comes before the '>'",
                            "write cmd > FILE 2>&1, or cmd &> FILE",
                        );
                        merged = false;
                    }
                    to_file = true;
                }
                _ => {}
            }
            self.word(&r.target, at, ctx, None);
        }
    }

    fn command(&mut self, c: &SimpleCommand, ctx: Ctx) {
        let at = self.base + c.start;
        for (name, value) in &c.assignments {
            // `name[1]=value` changes one item.
            if let Some((list, index)) = name
                .trim_end_matches('+')
                .strip_suffix(']')
                .and_then(|n| n.split_once('['))
            {
                self.index(list, index, at, ctx, Some(list));
                self.word(value, at, ctx, Some(list));
                self.assign(list, Kind::List, None, at, ctx, false);
                continue;
            }
            // `name+=value` reads the variable too, and may start it.
            let (name, appends) = match name.strip_suffix('+') {
                Some(name) => (name, true),
                None => (name.as_str(), false),
            };
            self.word(value, at, ctx, Some(name));
            self.list_value(name, value, at);
            let (kind, text) = match appends {
                true => (Kind::Unknown, None),
                false => (value_kind(value), literal(value)),
            };
            self.assign(name, kind, text, at, ctx, !c.words.is_empty());
        }
        for w in &c.words {
            self.word(w, at, ctx, None);
        }
        self.redirects(&c.redirects, at, ctx);

        let Some(first) = c.words.first() else {
            return;
        };
        let Some(name) = literal(first) else {
            if matches!(first.parts.first(), Some(WordPart::Literal(s)) if s == "[") {
                self.error(
                    at,
                    format!("'{}' is run as a command", first.raw_approx()),
                    "put a space after the [",
                );
            }
            if let [WordPart::Var(v), WordPart::Literal(rest), ..] = first.parts.as_slice() {
                if rest.starts_with('=') {
                    self.error(
                        at,
                        format!("an assignment has no '$': '${v}{rest}' is run as a command"),
                        &format!("write {v}=..."),
                    );
                }
            }
            return;
        };
        let args = &c.words[1..];
        let empties = c
            .assignments
            .last()
            .filter(|(_, v)| v.parts.is_empty())
            .map(|(k, _)| k.clone());
        let countable = args.iter().all(|w| {
            is_one_word(w) || matches!(w.parts.as_slice(), [WordPart::Var(n)] if is_valid_ident(n))
        });
        let vars = args
            .iter()
            .filter_map(|w| match w.parts.as_slice() {
                [WordPart::Var(v)] => Some((v.clone(), self.find_var(at, v))),
                _ => None,
            })
            .collect();
        self.calls.push(Call {
            name: name.clone(),
            raw: c.raw.clone(),
            at,
            ctx,
            args: countable.then_some(args.len()),
            next: args.first().and_then(literal),
            empties,
            vars,
        });
        if first.is_plain_literal() || is_builtin(&name) {
            self.builtin(&name, args, c, at, ctx);
        }
    }

    // ---- builtins ------------------------------------------------------------

    fn builtin(&mut self, name: &str, args: &[Word], c: &SimpleCommand, at: usize, ctx: Ctx) {
        let texts: Vec<Option<String>> = args.iter().map(literal).collect();
        match name {
            "test" | "[" => self.test(name, args, c, at),
            "source" | "." => self.read_sourced(args.first()),
            "module" => {
                if texts.first().is_some_and(|t| t.as_deref() == Some("load")) {
                    for t in &texts[1..] {
                        match t {
                            Some(m) => self.read_module(m),
                            None => self.opaque = true,
                        }
                    }
                }
            }
            "alias" => {
                for w in args {
                    if let Some((k, _)) = crate::parser::try_split_assignment(w) {
                        self.commands.insert(k);
                    } else if let Some((k, _)) =
                        literal(w).as_deref().and_then(|t| t.split_once('='))
                    {
                        self.commands.insert(k.to_string());
                    }
                }
            }
            "type" | "which" => self.commands.extend(texts.into_iter().flatten()),
            "export" | "set" => self.set_or_export(name, args, &texts, at, ctx),
            "shopt" => {
                let of_set = texts
                    .iter()
                    .flatten()
                    .any(|t| t.starts_with('-') && t.contains('o'));
                for t in texts.iter().flatten().filter(|_| !of_set) {
                    if !t.starts_with('-') && !crate::shopt::exists(t) {
                        self.error(at, format!("'shopt' has no option {t}"), "shopt lists them");
                    }
                }
            }
            "enable" => {
                for t in texts.iter().flatten().filter(|t| !t.starts_with('-')) {
                    if !is_builtin(t) {
                        self.error(at, format!("'{t}' is not a builtin"), "enable lists them");
                    }
                }
            }
            "read" => self.read_builtin(&texts, at, ctx),
            "declare" | "typeset" => self.set_or_export("export", args, &texts, at, ctx),
            "let" => {
                for t in texts.iter().flatten() {
                    self.arithmetic(t, at, ctx, None);
                }
            }
            "mapfile" | "readarray" => {
                let name = texts.last().cloned().flatten();
                let name = name.filter(|n| is_valid_ident(n));
                let name = name.unwrap_or_else(|| "MAPFILE".to_string());
                self.assign(&name, Kind::List, None, at, ctx, false);
            }
            "local" | "readonly" => self.set_or_export("export", args, &texts, at, ctx),
            // What it runs cannot be seen.
            "eval" => self.opaque = true,
            "getopts" => {
                if let Some(Some(n)) = texts.get(1) {
                    self.assign(n, Kind::Text, None, at, ctx, false);
                }
                for n in ["OPTARG", "OPTIND"] {
                    self.assign(n, Kind::Text, None, at, ctx, false);
                }
                if let Some(f) = ctx.func {
                    self.functions[f].positional = true;
                }
            }
            "shift" => {
                if let Some(f) = ctx.func {
                    self.functions[f].positional = true;
                }
            }
            "exit" => {
                if let Some(w) = args.first() {
                    self.status_number("exit", w, at);
                }
            }
            "printf" => {
                let into = texts.first().is_some_and(|t| t.as_deref() == Some("-v"));
                if let Some(Some(n)) = texts.get(1).filter(|_| into) {
                    self.assign(n, Kind::Text, None, at, ctx, false);
                }
                if let Some(bad) = texts
                    .get(if into { 2 } else { 0 })
                    .and_then(|t| t.as_deref())
                    .and_then(unknown_conversion)
                {
                    self.warn(
                        at,
                        format!("printf does not know '{bad}', and prints it as it is"),
                        "it knows %s %b %c %d %i %u %o %x %X %e %f %g %q %(FORMAT)T and %%",
                    );
                }
            }
            _ => {}
        }
    }

    fn set_or_export(
        &mut self,
        cmd: &str,
        args: &[Word],
        texts: &[Option<String>],
        at: usize,
        ctx: Ctx,
    ) {
        if cmd == "set" && args.len() >= 3 && texts[1].as_deref() == Some("=") {
            if let Some(n) = &texts[0] {
                self.assign(n, Kind::Text, None, at, ctx, false);
            }
            return;
        }
        for (w, t) in args.iter().zip(texts) {
            if let Some((n, v)) = crate::parser::try_split_assignment(w) {
                let n = n.trim_end_matches('+').to_string();
                if value_kind(&v) == Kind::List {
                    self.assign(&n, Kind::List, None, at, ctx, false);
                    continue;
                }
                let list =
                    matches!(v.parts.first(), Some(WordPart::Literal(s)) if s.starts_with('['));
                if list && args.len() > 1 {
                    self.error(
                        at,
                        format!("'{cmd}' cannot assign a list"),
                        &format!("write {n}=[a b] without {cmd}"),
                    );
                    self.assign(&n, Kind::Unknown, None, at, ctx, false);
                    return;
                }
                self.assign(&n, Kind::Text, literal(&v), at, ctx, false);
                if cmd == "export" {
                    self.exported.insert(n);
                }
                continue;
            }
            let Some(t) = t else { continue };
            if cmd == "export" {
                if is_valid_ident(t) {
                    self.exported.insert(t.clone());
                }
                continue;
            }
            if t == "--" {
                return;
            }
            if let Some(flags) = t.strip_prefix(['-', '+']) {
                if let Some(bad) = flags.chars().find(|c| !"abBCefhHkmnptuvxoEPT".contains(*c)) {
                    self.warn(
                        at,
                        format!("'set' has no option -{bad}"),
                        "set -o lists the options it has",
                    );
                    return;
                }
            }
        }
    }

    fn read_builtin(&mut self, texts: &[Option<String>], at: usize, ctx: Ctx) {
        let mut any = false;
        let mut i = 0;
        // Options come first, together or not: `-ra NAME`, `-n1`.
        while let Some(letters) = texts
            .get(i)
            .and_then(Option::as_deref)
            .and_then(|t| t.strip_prefix('-'))
            .filter(|l| !l.is_empty())
        {
            let letters = letters.to_string();
            i += 1;
            if letters == "-" {
                break;
            }
            for (at_letter, letter) in letters.char_indices() {
                let rest = &letters[at_letter + letter.len_utf8()..];
                match letter {
                    'r' | 's' | 'e' => continue,
                    'a' | 'd' | 'i' | 'n' | 'N' | 'p' | 't' | 'u' => {
                        let value = match rest {
                            "" => {
                                i += 1;
                                texts.get(i - 1).cloned().flatten()
                            }
                            glued => Some(glued.to_string()),
                        };
                        if letter == 'a' {
                            any = true;
                            if let Some(n) = &value {
                                self.assign(n, Kind::List, None, at, ctx, false);
                            }
                        }
                    }
                    _ => self.error(
                        at,
                        format!("'read' has no option -{letter}"),
                        "it has -a, -d, -e, -i, -n, -N, -p, -r, -s, -t and -u",
                    ),
                }
                break;
            }
        }
        for name in texts.iter().skip(i) {
            any = true;
            if let Some(n) = name {
                self.assign(n, Kind::Text, None, at, ctx, false);
            }
        }
        if !any {
            self.assign("REPLY", Kind::Text, None, at, ctx, false);
        }
    }

    /// `test` fails with status 2 on what it does not understand.
    fn test(&mut self, name: &str, args: &[Word], c: &SimpleCommand, at: usize) {
        let mut args = args;
        for w in args.windows(2) {
            if matches!(literal(&w[0]).as_deref(), Some("-z" | "-n")) {
                self.guard(&w[1]);
            }
        }
        if let [w] = args {
            self.guard(w);
        }
        if name == "[" {
            match args.split_last() {
                Some((last, rest)) if literal(last).as_deref() == Some("]") => args = rest,
                _ => {
                    self.error(
                        at,
                        "'[' needs a ']' as its last word",
                        "put a space before the ]",
                    );
                    return;
                }
            }
        }
        // A variable is one word, unless it is a list, and then the test is
        // wrong in another way.
        let sh = self.sh;
        let one = |w: &Word| {
            let var = |p: &WordPart| match p {
                WordPart::Var(_) | WordPart::Param { .. } if sh => false,
                WordPart::Var(n) | WordPart::Param { name: n, .. } => n != "@",
                _ => false,
            };
            w.parts.iter().all(|p| {
                if sh && matches!(p, WordPart::CmdSubst(_)) {
                    return false;
                }
                var(p)
                    || is_one_word(&Word {
                        parts: vec![p.clone()],
                    })
            })
        };
        if !args.iter().all(one) {
            return;
        }
        // `test 5 > 3` writes to a file called 3.
        if let ([_], [r]) = (args, c.redirects.as_slice()) {
            let op = match r.kind {
                RedirectKind::StdoutTrunc => Some((">", "-gt")),
                RedirectKind::Stdin => Some(("<", "-lt")),
                _ => None,
            };
            if let Some((sign, word)) = op {
                self.error(
                    at,
                    format!("'{sign}' is a redirection here, not a comparison"),
                    &format!("compare numbers with {word}"),
                );
                return;
            }
        }
        // `-a` and `-o` join tests of any length.
        if args.len() > 2
            && args
                .iter()
                .skip(1)
                .any(|w| matches!(literal(w).as_deref(), Some("-a" | "-o")))
        {
            return;
        }
        let mut negated = false;
        while args.len() > 2 && literal(&args[0]).as_deref() == Some("!") {
            let compares = literal(&args[1]).is_some_and(|op| BINARY.contains(&op.as_str()));
            if args.len() == 3 && compares {
                break;
            }
            args = &args[1..];
            negated = !negated;
        }
        let t: Vec<Option<String>> = args.iter().map(literal).collect();
        let t: Vec<Option<&str>> = t.iter().map(|t| t.as_deref()).collect();
        let plain = |w: &Word| w.is_plain_literal();
        match (args, t.as_slice()) {
            ([w], _) => {
                let glued = w
                    .parts
                    .iter()
                    .any(|p| matches!(p, WordPart::Literal(s) if s.contains('=')));
                if glued {
                    self.error(
                        at,
                        format!(
                            "this is always {}: it tests one word that contains '='",
                            if negated { "false" } else { "true" }
                        ),
                        "put spaces around the =",
                    );
                }
            }
            ([a, _], [Some(op), _])
                if plain(a) && !matches!(*op, "!" | "-a") && !UNARY.contains(op) =>
            {
                let hint = format!("it knows {}", UNARY.join(" "));
                let message = if op.starts_with('-') && op.len() > 1 {
                    format!("'test' has no {op}, so this fails")
                } else {
                    "this test is incomplete, so it fails".to_string()
                };
                self.error(at, message, &hint);
            }
            ([_, b], [None, Some(op)]) if plain(b) && BINARY.contains(op) => {
                self.error(at, format!("nothing follows '{op}', so this fails"), "");
            }
            ([_, o, _], [_, Some(op), _]) if plain(o) && !BINARY.contains(op) => {
                let hint = format!("it knows {}", BINARY.join(" "));
                self.error(
                    at,
                    format!("'test' cannot compare with '{op}', so this fails"),
                    &hint,
                );
            }
            ([_, o, _], [a, Some(op), b]) if plain(o) && op.starts_with('-') => {
                for v in [a, b].into_iter().flatten() {
                    if v.trim().parse::<i64>().is_err() {
                        self.error(
                            at,
                            format!("{op} compares whole numbers, and '{v}' is not one"),
                            "compare text with = and !=",
                        );
                    }
                }
            }
            _ if args.len() > 3 => {
                self.error(
                    at,
                    "this test has too many words, so it fails",
                    "join two tests with -a, -o, && or ||, and end a condition with 'then' or a line break",
                );
            }
            _ => {}
        }
    }

    /// The script handles the case that the variables in `w` are empty.
    fn guard(&mut self, w: &Word) {
        for p in flat_parts(w) {
            if let WordPart::Var(n) = p {
                self.guarded.insert(n.clone());
            }
        }
    }

    /// `files | where COLUMN OP VALUE`, `procs | sort-by COLUMN`.
    fn table_filter(&mut self, from: &SimpleCommand, filter: &SimpleCommand) {
        let words = |c: &SimpleCommand| c.words.iter().map(literal).collect::<Vec<_>>();
        let (from, args) = (words(from), words(filter));
        let at = self.base + filter.start;
        let [Some(name), args @ ..] = args.as_slice() else {
            return;
        };
        let args: Vec<_> = args
            .iter()
            .filter(|a| a.as_deref() != Some("--json"))
            .collect();
        let mut columns = Vec::new();
        match name.as_str() {
            "where" => {
                for chunk in args.chunks(4) {
                    let [col, op, _, rest @ ..] = chunk else {
                        self.error(
                            at,
                            "'where' needs COLUMN OP VALUE",
                            "for example: files | where size > 1mb",
                        );
                        return;
                    };
                    if let Some(op) = op.as_ref().filter(|o| !crate::filter::is_operator(o)) {
                        self.error(
                            at,
                            format!("'where' has no operator '{op}'"),
                            "it knows = != > >= < <= and contains",
                        );
                        return;
                    }
                    if let Some(Some(w)) = rest.first() {
                        if w != "and" && w != "or" {
                            self.error(
                                at,
                                format!("'where' expects 'and' or 'or', not '{w}'"),
                                "quote a value that has spaces",
                            );
                            return;
                        }
                    }
                    columns.push(*col);
                }
            }
            "sort-by" => {
                columns = args;
                columns.retain(|a| !matches!(a.as_deref(), Some("-r" | "--reverse")));
            }
            _ => return,
        }
        let Some(known) = from
            .first()
            .and_then(|f| f.as_deref())
            .filter(|f| !self.functions.iter().any(|x| x.name == *f))
            .and_then(|f| table_columns(f, &from[1..]))
        else {
            return;
        };
        for col in columns.into_iter().flatten() {
            if !known.contains(&col.to_lowercase().replace(' ', "_").as_str()) {
                let table = from[0].as_deref().unwrap_or("");
                self.error(
                    at,
                    format!("the table of '{table}' has no column '{col}'"),
                    &format!("it has {}", known.join(", ")),
                );
            }
        }
    }

    // ---- words -----------------------------------------------------------------

    fn word(&mut self, w: &Word, at: usize, ctx: Ctx, updates: Option<&str>) {
        self.parts(&w.parts, at, ctx, updates);
    }

    fn parts(&mut self, parts: &[WordPart], at: usize, ctx: Ctx, updates: Option<&str>) {
        for p in parts {
            match p {
                WordPart::Literal(_) | WordPart::SingleQuoted(_) => {}
                WordPart::DoubleQuoted(inner) => self.parts(inner, at, ctx, updates),
                WordPart::Var(n) => self.read(n, at, ctx, updates),
                // Its name is only how the names it stands for start.
                WordPart::Param {
                    op: ParamOp::Names { .. },
                    ..
                } => {}
                WordPart::Param { name, op, .. } => {
                    self.read(name, at, ctx, updates);
                    self.param_op(name, op, at, ctx, updates);
                }
                WordPart::CmdSubst(cmd) | WordPart::ProcSubst { command: cmd, .. } => {
                    let open = match p {
                        WordPart::ProcSubst { reads: true, .. } => '>',
                        WordPart::ProcSubst { .. } => '<',
                        _ => '$',
                    };
                    let start = match self.find(at, &format!("{open}({cmd})")) {
                        Some(start) => start + 2,
                        None => match self.find(at, &format!("`{cmd}`")) {
                            Some(start) => start + 1,
                            None => continue,
                        },
                    };
                    let inner = Ctx {
                        func: ctx.func,
                        in_loop: false,
                        captured: true,
                        ..ctx
                    };
                    let from = self.reads.len();
                    self.script(cmd, start, inner);
                    for r in &mut self.reads[from..] {
                        r.updates = r.updates.take().or(updates.map(String::from));
                    }
                }
                WordPart::Arith(expr) => self.arithmetic(expr, at, ctx, updates),
                WordPart::Pairs(items) => {
                    for (key, value) in items {
                        if let Some(key) = key {
                            self.word(key, at, ctx, updates);
                        }
                        self.word(value, at, ctx, updates);
                    }
                }
                WordPart::List { items, .. } => {
                    for w in items {
                        self.word(w, at, ctx, updates);
                    }
                }
            }
        }
    }

    fn param_op(&mut self, name: &str, op: &ParamOp, at: usize, ctx: Ctx, updates: Option<&str>) {
        match op {
            ParamOp::Default(w) | ParamOp::Alternative(w) | ParamOp::Assign(w) => {
                self.guarded.insert(name.to_string());
                self.word(w, at, ctx, updates);
                if matches!(op, ParamOp::Assign(_)) {
                    self.assign(name, Kind::Text, None, at, ctx, false);
                }
            }
            ParamOp::Length | ParamOp::Indirect | ParamOp::Transform(_) => {}
            ParamOp::Case { pattern, .. } => {
                if let Some(p) = pattern {
                    self.word(p, at, ctx, updates);
                }
            }
            ParamOp::Required(w) => {
                self.guarded.insert(name.to_string());
                self.word(w, at, ctx, updates);
            }
            ParamOp::Substring { offset, length } => {
                self.arithmetic(offset, at, ctx, updates);
                if let Some(length) = length {
                    self.arithmetic(length, at, ctx, updates);
                }
            }
            ParamOp::Index(expr) => self.index(name, expr, at, ctx, updates),
            ParamOp::Count | ParamOp::Keys { .. } | ParamOp::Names { .. } => {}
            ParamOp::IfUnset(op) => self.param_op(name, op, at, ctx, updates),
            ParamOp::Item { index, op } => {
                self.index(name, index, at, ctx, updates);
                self.param_op(name, op, at, ctx, updates);
            }
            ParamOp::All { op, .. } => {
                if let Some(op) = op {
                    self.param_op(name, op, at, ctx, updates);
                }
            }
            ParamOp::TrimStart { pattern, .. } | ParamOp::TrimEnd { pattern, .. } => {
                self.word(pattern, at, ctx, updates);
            }
            ParamOp::Replace { pattern, with, .. } => {
                self.word(pattern, at, ctx, updates);
                self.word(with, at, ctx, updates);
            }
        }
    }

    /// May `name` be a list with names as keys? A key is text and an index is
    /// arithmetic. Which one it is depends on `declare -A`, and through
    /// `declare -n` on another variable.
    fn has_keys(&self, name: &str) -> bool {
        let declared = |o: &str| self.text.contains(&format!(" -{o} "));
        declared("A") || declared("n") || self.text.contains(&format!("-A {name}"))
    }

    /// What is between the brackets of `name[...]`.
    fn index(&mut self, name: &str, index: &str, at: usize, ctx: Ctx, updates: Option<&str>) {
        if self.has_keys(name) {
            let chars: Vec<char> = index.chars().collect();
            if let Ok(key) = crate::lexer::lex_key(&chars) {
                self.word(&key, at, ctx, updates);
            }
        } else {
            self.arithmetic(index, at, ctx, updates);
        }
    }

    fn arithmetic(&mut self, expr: &str, at: usize, ctx: Ctx, updates: Option<&str>) {
        let at = self.find(at, expr).unwrap_or(at);
        // As `expand_arith` does it: expansions count as one operand.
        let mut text = expr.to_string();
        if expr.contains("${") || expr.contains("$(") {
            let chars: Vec<char> = expr.chars().collect();
            let Ok(parts) = crate::lexer::lex_quoted_text(&chars, &mut 0) else {
                return;
            };
            text.clear();
            for p in &parts {
                match p {
                    WordPart::Literal(s) => text.push_str(s),
                    WordPart::Var(n) => text.push_str(&format!("${n}")),
                    _ => {
                        self.parts(std::slice::from_ref(p), at, ctx, updates);
                        text.push_str("(1)");
                    }
                }
            }
        }
        if self.has_keys("\0") {
            text = without_keys(&text);
        }
        match crate::arith::eval_assigning(self.shell, &text) {
            Ok((_, assigned)) => {
                for (name, _) in assigned {
                    let name = name.split('[').next().unwrap_or(&name);
                    self.assign(name, Kind::Text, None, at, ctx, false);
                }
            }
            // Variables have no value here, so they divide by zero.
            Err(e) if e == "division by zero" => {}
            Err(e) => {
                let hint = if text.contains("$#") || text.contains("$@") {
                    "store it in a variable first: n=$#"
                } else if text.contains('.') {
                    "a decimal number is written like 1.5"
                } else {
                    ""
                };
                self.error(at, format!("wrong arithmetic: {e}"), hint);
            }
        }
        let mut names = Vec::new();
        let mut word = String::new();
        for c in text.chars().chain([' ']) {
            // The letters of `16#ff` are digits.
            let based = c == '#' && word.parse::<u8>().is_ok();
            if c.is_ascii_alphanumeric() || c == '_' || based {
                word.push(c);
            } else {
                names.push(std::mem::take(&mut word));
            }
        }
        for n in names.iter().filter(|n| is_valid_ident(n)) {
            self.reads.push(Read {
                name: n.clone(),
                at: self.find(at, n).unwrap_or(at),
                func: ctx.func,
                updates: updates.map(String::from),
            });
        }
        // `$1` in arithmetic uses the arguments, too.
        if let Some(f) = ctx.func.filter(|_| text.contains('$')) {
            self.functions[f].positional |= text
                .split('$')
                .skip(1)
                .any(|s| s.starts_with(|c: char| c.is_ascii_digit()));
        }
    }

    fn read(&mut self, name: &str, at: usize, ctx: Ctx, updates: Option<&str>) {
        if !is_valid_ident(name) {
            let is_arg =
                matches!(name, "@" | "*" | "#") || name.parse().is_ok_and(|n: usize| n > 0);
            if let Some(f) = ctx.func.filter(|_| is_arg) {
                self.functions[f].positional = true;
            }
            return;
        }
        self.reads.push(Read {
            name: name.to_string(),
            at: self.find_var(at, name),
            func: ctx.func,
            updates: updates.map(String::from),
        });
    }

    fn assign(
        &mut self,
        name: &str,
        kind: Kind,
        literal: Option<String>,
        at: usize,
        ctx: Ctx,
        scoped: bool,
    ) {
        self.assigns.push(Assign {
            name: name.to_string(),
            kind,
            literal,
            at,
            func: ctx.func,
            scoped,
        });
    }

    /// `x=[a, b]` and `json=[1,2]`: commas and brackets that get lost.
    fn list_value(&mut self, name: &str, value: &Word, at: usize) {
        let [WordPart::List { items, .. }] = value.parts.as_slice() else {
            return;
        };
        let bare = |w: &Word| -> String {
            let text = w.parts.iter().map(|p| match p {
                WordPart::Literal(s) => s.as_str(),
                _ => "\"",
            });
            text.collect()
        };
        let comma = items.iter().any(|w| {
            let t = bare(w);
            t.len() > 1 && (t.ends_with(',') || t.starts_with(','))
        });
        if items.len() > 1 && comma {
            self.warn(
                at,
                "commas do not separate the items of a list, they become part of them",
                &format!("write {name}=[a b c]"),
            );
        } else if let [item] = items.as_slice() {
            let t = bare(item);
            if t.contains(',') || t.contains("::") || t.starts_with('{') {
                self.warn(
                    at,
                    "this is a list with one item, and the brackets are dropped",
                    &format!("for text write {name}='[...]', for a list {name}=[a b c]"),
                );
            }
        }
    }

    /// An item after `for x in` that looks like several but is one.
    fn loop_item(&mut self, w: &Word, at: usize) {
        match w.parts.as_slice() {
            [WordPart::CmdSubst(cmd)] if !self.sh => {
                let pos = self.find(at, &format!("$({cmd})")).unwrap_or(at);
                self.warn(
                    pos,
                    "the loop runs once, with the whole output as one item",
                    "for one item per line: lines=[$(command)], then for x in $lines",
                );
            }
            [WordPart::Var(n)] if is_valid_ident(n) => {
                let pos = self.find_var(at, n);
                self.loops_over.push((n.clone(), pos));
            }
            _ => {}
        }
    }

    // ---- checks that need the whole script -----------------------------------

    fn finish(&mut self) {
        self.check_calls();
        self.check_unset();
        if !self.sh {
            self.check_lost_assignments();
            self.check_text_as_list();
        }
    }

    fn check_calls(&mut self) {
        let calls = std::mem::take(&mut self.calls);
        for c in &calls {
            let defs: Vec<&Function> = self.functions.iter().filter(|f| f.name == c.name).collect();
            let elsewhere = self.commands.contains(&c.name) || is_builtin(&c.name);
            if !defs.is_empty() {
                // A builtin or program of that name would run instead.
                let early = c.ctx.func.is_none()
                    && !c.ctx.in_loop
                    && !elsewhere
                    && defs.iter().all(|f| f.at > c.at)
                    && Shell::find_executable(&c.name).is_none();
                let max = defs.iter().map(|f| f.params.len()).max().unwrap_or(0);
                let fixed = defs.iter().all(|f| !f.positional);
                if early {
                    self.error(
                        c.at,
                        format!("'{}' is called before it is defined", c.name),
                        "move the fn above the first call",
                    );
                } else if let Some(n) = c.args.filter(|n| {
                    fixed && *n > max && c.vars.iter().all(|(v, _)| !self.sh && self.is_text(v))
                }) {
                    self.warn(
                        c.at,
                        format!(
                            "'{}' takes {max} argument{}, and this passes {n}",
                            c.name,
                            if max == 1 { "" } else { "s" }
                        ),
                        "",
                    );
                }
                continue;
            }
            if elsewhere {
                continue;
            }
            if let Some((message, hint)) = foreign_word(c) {
                self.error(c.at, message, &hint);
                continue;
            }
            let skip = self.opaque
                || c.name == "?"
                || c.name.is_empty()
                || c.name.contains(['*', '['])
                || crate::sys::is_path_like(&c.name)
                || Shell::find_executable(&c.name).is_some();
            if skip {
                continue;
            }
            let similar = self.similar_command(&c.name);
            if similar.is_none() && c.ctx.conditional {
                continue;
            }
            let hint = match similar {
                Some(s) => format!("did you mean {s}?"),
                None if crate::intent::looks_like_natural_language(&c.raw) => {
                    "in a script, ish prints a plan for plain English and does not run it".into()
                }
                None => String::new(),
            };
            self.warn(
                c.at,
                format!("command not found on this machine: {}", c.name),
                &hint,
            );
        }
        self.calls = calls;
    }

    fn similar_command(&self, name: &str) -> Option<String> {
        let own = self.functions.iter().map(|f| f.name.as_str());
        let known = own
            .chain(self.commands.iter().map(String::as_str))
            .chain(all_builtins().iter().copied());
        if let Some(s) = known.filter(|k| similar(name, k)).min() {
            return Some(s.to_string());
        }
        if name.len() < 4 {
            return None;
        }
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flat_map(|d| d.flatten())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| similar(name, n))
            .min()
    }

    /// Variables that nothing ever sets.
    fn check_unset(&mut self) {
        if self.opaque {
            return;
        }
        let mut set: HashSet<&str> = self.assigns.iter().map(|a| a.name.as_str()).collect();
        set.extend(
            self.functions
                .iter()
                .flat_map(|f| f.params.iter().map(String::as_str)),
        );
        set.extend(self.outside.keys().map(String::as_str));
        set.extend(self.exported.iter().map(String::as_str));
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        // A function may set through a reference what it is given the name of.
        let refers = ["local", "declare", "typeset"]
            .iter()
            .any(|c| self.text.contains(&format!("{c} -n ")));
        let given = |n: &str| refers && self.calls.iter().any(|c| c.next.as_deref() == Some(n));
        for r in &self.reads {
            let n = r.name.as_str();
            let special = matches!(
                n,
                "PWD"
                    | "REPLY"
                    | "MODULE_DIR"
                    | "MODULE_NAME"
                    | "FUNCNAME"
                    | "BASH_SOURCE"
                    | "BASH_LINENO"
            );
            if special
                || n.starts_with("COMP_")
                || n.starts_with("READLINE_")
                || set.contains(n)
                || self.guarded.contains(n)
                || given(n)
                || std::env::var_os(n).is_some()
                || !seen.insert(n)
            {
                continue;
            }
            let alike = set.iter().filter(|s| similar(n, s)).min();
            // Names in capitals usually come from the environment.
            let environment = !n.contains(|c: char| c.is_ascii_lowercase());
            if environment && alike.is_none() {
                continue;
            }
            let hint = match alike {
                Some(s) => format!("did you mean ${s}?"),
                None => format!("if it may be empty, write ${{{n}:-}}"),
            };
            found.push((r.at, format!("${n} is never set"), hint));
        }
        for (at, message, hint) in found {
            self.warn(at, message, &hint);
        }
    }

    /// A function changes a variable that only code outside it looks at.
    fn check_lost_assignments(&mut self) {
        let reachable = self.reachable();
        let mut found = Vec::new();
        for a in &self.assigns {
            let Some(f) = a.func else { continue };
            if a.scoped || self.exported.contains(&a.name) || std::env::var_os(&a.name).is_some() {
                continue;
            }
            // A function sees the variables of its caller.
            let inside = &reachable[f];
            let mut reads = self.reads.iter().filter(|r| r.name == a.name);
            let used_inside = reads.clone().any(|r| {
                r.func.is_some_and(|g| inside.contains(&g))
                    && r.updates.as_deref() != Some(a.name.as_str())
            });
            // Another function may read its own value, or that of its caller.
            let own = |g: usize| {
                self.functions[g].params.contains(&a.name)
                    || self
                        .assigns
                        .iter()
                        .filter(|b| b.name == a.name)
                        .filter_map(|b| b.func)
                        .any(|h| h != f && reachable[h].contains(&g))
            };
            let used_outside = reads.any(|r| match r.func {
                None => true,
                Some(g) => !inside.contains(&g) && !own(g),
            });
            if used_outside && !used_inside {
                found.push((
                    a.at,
                    format!(
                        "the new value of {} is lost when '{}' returns",
                        a.name, self.functions[f].name
                    ),
                ));
            }
        }
        for (at, message) in found {
            self.warn(
                at,
                message,
                "print the value and capture it with $(...), or export the variable",
            );
        }
    }

    /// For each function, itself and everything it may call.
    fn reachable(&self) -> Vec<HashSet<usize>> {
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, f) in self.functions.iter().enumerate() {
            by_name.entry(&f.name).or_default().push(i);
        }
        let mut calls = vec![HashSet::new(); self.functions.len()];
        for c in &self.calls {
            if let (Some(f), Some(to)) = (c.ctx.func, by_name.get(c.name.as_str())) {
                calls[f].extend(to);
            }
        }
        let from = |f: usize| {
            let mut out = HashSet::from([f]);
            let mut todo = vec![f];
            while let Some(f) = todo.pop() {
                todo.extend(calls[f].iter().filter(|g| out.insert(**g)));
            }
            out
        };
        (0..calls.len()).map(from).collect()
    }

    /// Does this variable only ever hold text, never a list?
    fn is_text(&self, name: &str) -> bool {
        let param = |f: &Function| f.params.iter().any(|p| p == name);
        let kinds: Vec<Kind> = self
            .assigns
            .iter()
            .filter(|a| a.name == name)
            .map(|a| a.kind)
            .chain(self.outside.get(name).copied())
            .chain(
                self.functions
                    .iter()
                    .filter(|f| param(f))
                    .map(|_| Kind::Text),
            )
            .collect();
        !kinds.is_empty() && kinds.iter().all(|k| *k == Kind::Text)
    }

    /// Text used as if it were split at spaces.
    fn check_text_as_list(&mut self) {
        let mut found = Vec::new();
        for (name, at) in &self.loops_over {
            if self.is_text(name) {
                found.push((
                    *at,
                    format!(
                        "the loop runs once: ${name} is text, and text is not split into words"
                    ),
                    format!("make it a list: {name}=[a b c], or {name}=[$(command)] for lines"),
                ));
            }
        }
        for c in &self.calls {
            if is_builtin(&c.name) {
                continue;
            }
            for (name, at) in &c.vars {
                let options = |a: &Assign| {
                    a.literal
                        .as_deref()
                        .is_some_and(|l| l.starts_with('-') && l.trim().contains(" -"))
                };
                let mut values = self.assigns.iter().filter(|a| a.name == *name);
                if self.is_text(name) && values.any(options) {
                    found.push((
                        *at,
                        format!("${name} is passed as one argument, with the spaces in it"),
                        format!("make it a list: {name}=[-a -b]"),
                    ));
                }
            }
        }
        for (at, message, hint) in found {
            self.warn(at, message, &hint);
        }
    }
}

/// The word that ends the block at this statement, if it always does.
fn leaves(kind: &StmtKind, ctx: Ctx) -> Option<&'static str> {
    match kind {
        StmtKind::Return(_) => Some("return"),
        StmtKind::Break if ctx.in_loop => Some("break"),
        StmtKind::Continue if ctx.in_loop => Some("continue"),
        StmtKind::List(l) if l.rest.is_empty() => match l.first.commands.as_slice() {
            [Command::Simple(c)] => {
                let name = c.words.first().filter(|w| w.is_plain_literal())?;
                (name.as_literal()? == "exit").then_some("exit")
            }
            _ => None,
        },
        _ => None,
    }
}

/// The text of a word without expansions.
fn literal(w: &Word) -> Option<String> {
    let mut out = String::new();
    for p in &w.parts {
        match p {
            WordPart::Literal(s) | WordPart::SingleQuoted(s) => out.push_str(s),
            WordPart::DoubleQuoted(inner) => {
                for p in inner {
                    let WordPart::Literal(s) = p else { return None };
                    out.push_str(s);
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Arithmetic with `m[key]` cut down to `m`.
fn without_keys(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for c in text.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Is there a `set -o sh` in the script?
fn turns_on_sh(text: &str) -> bool {
    text.split(['\n', ';', '&']).any(|command| {
        let words: Vec<&str> = command.split_whitespace().collect();
        words.first() == Some(&"set") && words.windows(2).any(|w| w == ["-o", "sh"])
    })
}

/// Is this always exactly one word? Not if it may be a list or a pattern.
fn is_one_word(w: &Word) -> bool {
    let is_args = |p: &WordPart| match p {
        WordPart::Var(n) => n == "@",
        WordPart::Param { op, .. } => matches!(
            op,
            ParamOp::All { star: false, .. }
                | ParamOp::Keys { star: false }
                | ParamOp::Names { star: false }
        ),
        _ => false,
    };
    w.parts.iter().all(|p| match p {
        WordPart::Literal(s) => !s.contains(['*', '?', '[']) || w.parts.len() == 1 && s == "[",
        WordPart::SingleQuoted(_)
        | WordPart::CmdSubst(_)
        | WordPart::ProcSubst { .. }
        | WordPart::Arith(_) => true,
        WordPart::DoubleQuoted(inner) => !inner.iter().any(is_args),
        WordPart::Var(n) => !is_valid_ident(n) && !is_args(p),
        WordPart::Param { .. } | WordPart::List { .. } | WordPart::Pairs(_) => false,
    })
}

fn flat_parts(w: &Word) -> Vec<&WordPart> {
    w.parts
        .iter()
        .flat_map(|p| match p {
            WordPart::DoubleQuoted(inner) => inner.iter().collect(),
            p => vec![p],
        })
        .collect()
}

fn value_kind(w: &Word) -> Kind {
    match w.parts.as_slice() {
        [WordPart::List { .. } | WordPart::Pairs(_)] => Kind::List,
        [WordPart::Var(n)] if n != "@" => Kind::Unknown,
        [WordPart::Param { .. }] => Kind::Unknown,
        _ => Kind::Text,
    }
}

/// The first `printf` conversion that the builtin does not have.
fn unknown_conversion(format: &str) -> Option<String> {
    let mut rest = format;
    while let Some(i) = rest.find('%') {
        let spec = &rest[i..];
        let len = spec[1..]
            .find(|c: char| !matches!(c, '0'..='9' | '.' | '-' | '+' | '#'))
            .map(|n| n + 1)?;
        let c = spec[len..].chars().next()?;
        let end = len + c.len_utf8();
        if "aA".contains(c) {
            return Some(spec[..end].to_string());
        }
        rest = &spec[end..];
    }
    None
}

/// The columns of the tables that builtins print, by the names `where` uses.
pub fn table_columns(cmd: &str, args: &[Option<String>]) -> Option<&'static [&'static str]> {
    let first = args.first().and_then(|a| a.as_deref());
    Some(match cmd {
        "files" | "ll" => &["name", "type", "mode", "size", "modified"],
        "procs" => &["pid", "cpu", "mem", "command"],
        "disk" => &["filesystem", "size", "used", "avail", "use%", "mounted"],
        "env" => &["variable", "value"],
        "kernel" => match first {
            None | Some("info" | "--json") => &["fact", "value"],
            Some("modules") => &["name", "size", "used by"],
            Some("params") => &["name", "value"],
            _ => return None,
        },
        "rc" => &["file", "kind", "status"],
        "history" if args.is_empty() => &["#", "when", "exit", "command"],
        "tx" if args.is_empty() => &["id", "kind", "state", "when", "items", "command"],
        "snap" if first == Some("list") => &["id", "label", "items", "created", "directory"],
        _ => return None,
    })
}

/// Commands that exist in other shells, and block words out of place.
fn foreign_word(c: &Call) -> Option<(String, String)> {
    let name = c.name.as_str();
    let unsupported = |hint: &str| {
        let message = format!("'{name}' is not supported in ish");
        Some((message, hint.to_string()))
    };
    if let Some(v) = &c.empties {
        if c.args == Some(0) && Shell::find_executable(name).is_none() {
            return Some((
                format!("'{name}' is run as a command, with {v} set to nothing"),
                format!("no space after the =: {v}={name}"),
            ));
        }
    }
    if matches!(c.next.as_deref(), Some("=" | "==" | "!="))
        && Shell::find_executable(name).is_none()
    {
        return Some((
            format!("'{name}' is run as a command here"),
            format!("to assign, write {name}=VALUE; to compare, use test"),
        ));
    }
    if name.len() > 1 && name.starts_with('[') {
        return Some((
            format!("'{name}' is run as a command"),
            "put a space after the [".into(),
        ));
    }
    match name {
        "end" | "fi" | "done" | "}" => Some((
            format!("'{name}' closes a block, but none is open here"),
            "remove it, or look for an 'end' too many above".into(),
        )),
        "then" | "elif" | "else" | "do" | "catch" => Some((
            format!("'{name}' does not belong to a block here"),
            "the block may have been closed too early".into(),
        )),
        "esac" | "]]" => Some((
            format!("'{name}' closes a block, but none is open here"),
            "remove it, or look for what opens it".into(),
        )),
        "setopt" => unsupported("set -o and shopt switch options"),
        _ => None,
    }
}

fn expansion_hint(at: &str) -> &'static str {
    let inner = at.strip_prefix("${").unwrap_or(at);
    let inner = &inner[..inner.find('}').unwrap_or(inner.len())];
    if inner.starts_with('!') {
        "a variable cannot be looked up by a computed name"
    } else {
        ""
    }
}

/// One typo apart: a character added, missing, changed or two swapped.
fn similar(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (short, long) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    if short.len() < 3 || long.len() - short.len() > 1 || a == b {
        return false;
    }
    let start = short.iter().zip(long).take_while(|(x, y)| x == y).count();
    let (s, l) = (&short[start..], &long[start..]);
    if short.len() < long.len() {
        // `host` and `host2` are two names, not a typo.
        return s == &l[1..] && !l[0].is_ascii_digit();
    }
    let changed = s[1..] == l[1..] && !(s[0].is_ascii_digit() && l[0].is_ascii_digit());
    let swapped = s.len() > 1 && s[0] == l[1] && s[1] == l[0] && s[2..] == l[2..];
    changed || swapped
}
