use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::env;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::ast::Statement;
use crate::history::History;
use crate::snapshot::SnapshotStore;

#[derive(Debug, Clone)]
pub struct FunctionDef {
    /// The definition as it was written, for `declare -f`.
    pub source: String,
    /// It was defined under `set -o sh` and runs that way.
    pub sh: bool,
    /// The file it was defined in.
    pub file: String,
    pub params: Vec<String>,
    pub body: Vec<Statement>,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: usize,
    pub pid: u32,
    pub command: String,
    pub running: bool,
    pub stopped: bool,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub auto_snapshot: bool,
    pub auto_snapshot_max_bytes: u64,
    pub confirm_dangerous: bool,
    pub llm_provider: String, // "auto", "offline" or a name in `ai::PROVIDERS`
    pub llm_model: Option<String>,
    pub llm_url: Option<String>,
    pub show_git_branch: bool,
    pub interactive: bool,
    pub auto_intent: bool,
}

impl Default for Config {
    fn default() -> Self {
        let auto_snapshot = env::var("INTENTSHELL_AUTO_SNAP")
            .map(|v| v != "0" && v.to_lowercase() != "false" && v.to_lowercase() != "off")
            .unwrap_or(true);
        let max_mb: u64 = env::var("INTENTSHELL_SNAP_MAX_MB")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(50);
        let llm_provider =
            env::var("INTENTSHELL_LLM_PROVIDER").unwrap_or_else(|_| "auto".to_string());
        let llm_model = env::var("INTENTSHELL_LLM_MODEL")
            .ok()
            .filter(|s| !s.is_empty());
        let llm_url = env::var("INTENTSHELL_LLM_URL")
            .ok()
            .filter(|s| !s.is_empty());
        let auto_intent = env::var("INTENTSHELL_AUTO_INTENT")
            .map(|v| v != "0" && v.to_lowercase() != "false")
            .unwrap_or(true);
        Self {
            auto_snapshot,
            auto_snapshot_max_bytes: max_mb * 1024 * 1024,
            confirm_dangerous: true,
            llm_provider,
            llm_model,
            llm_url,
            show_git_branch: true,
            interactive: false,
            auto_intent,
        }
    }
}

/// Pending `break` / `continue`, consumed by the innermost enclosing loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopSignal {
    Break,
    Continue,
}

/// Options of `set` that are off unless a script asks for them.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// `set -a`: every variable that is set is exported.
    pub allexport: bool,
    /// `set -C`: `>` does not overwrite a file.
    pub noclobber: bool,
    /// `set -n`: read commands without running them.
    pub noexec: bool,
    /// `set -E`: functions, `( )` and `$( )` run the ERR trap too.
    pub errtrace: bool,
    /// `set -T`: the same for the DEBUG trap.
    pub functrace: bool,
    /// `set -m`: programs get process groups of their own and the terminal.
    pub monitor: bool,
    /// `set -P`: `cd` and `pwd` use the real path of a directory.
    pub physical: bool,
    /// `set -v`: print the lines of a script as they are read.
    pub verbose: bool,
    /// `set -o sh`: variables split into words, hold patterns and are global,
    /// as in `sh`.
    pub sh: bool,
    /// `set +B`: `{a,b}` is text.
    pub no_braces: bool,
    /// `set +h`. There is no table of programs to use or not.
    pub no_hash: bool,
    /// `set +o history`: commands are not written down.
    pub no_history: bool,
    /// `set -k`: `NAME=value` anywhere in a command is for its environment.
    pub keyword: bool,
    /// `set -p`: only reported, because `ish` takes no functions or options from
    /// its environment that this would keep out.
    pub privileged: bool,
    /// `set -t`: end after the line that runs.
    pub onecmd: bool,
    /// `set -o posix`, which turns `sh` on.
    pub posix: bool,
    /// `set -o ignoreeof`: Ctrl+D does not end the shell.
    pub ignoreeof: bool,
    /// `set -o vi`: the keys of `vi` at the prompt.
    pub vi: bool,
    /// `set -H`: `!!` and the like stand for commands of the history.
    pub histexpand: bool,
    /// `set -b`: tell at once when a job ends.
    pub notify: bool,
}

impl Options {
    /// Do commands go into the history?
    pub fn records(&self) -> bool {
        !self.no_history
    }
}

/// Everything about one variable, to put it back later.
#[derive(Debug, Clone)]
pub struct SavedVar {
    text: Option<String>,
    list: Option<Vec<String>>,
    keys: Option<Vec<String>>,
    reference: Option<String>,
    attributes: Option<String>,
    exported: Option<std::ffi::OsString>,
}

pub struct Shell {
    pub vars: HashMap<String, String>,
    /// Items of the variables that hold a list. `vars` has the same names with
    /// the items joined by spaces.
    pub lists: HashMap<String, Vec<String>>,
    /// The keys of the lists made with `declare -A`, in the order of the items.
    pub keys: HashMap<String, Vec<String>>,
    /// `declare -n`: names that stand for another variable.
    pub refs: HashMap<String, String>,
    /// Variables that this function set through a reference, which its caller
    /// gets.
    pub through_refs: HashSet<String>,
    /// For each running function what its `local` variables were outside, or
    /// `None` if all its variables are local.
    pub locals: Vec<Option<HashMap<String, SavedVar>>>,
    pub aliases: HashMap<String, String>,
    /// Aliases being run now. Their names mean the command itself, so
    /// `alias ls='ls -l'` works and a circle of aliases ends.
    pub active_aliases: Vec<String>,
    /// Startup files are running: `INTENTSHELL_*` set there takes effect.
    pub in_startup: bool,
    /// A preview is being made. Commands in it are kept here instead of being
    /// run, and variables do not change.
    pub preview: Option<Vec<String>>,
    /// Directories that commands made, by record, until what they put inside
    /// is written down for `undo`.
    pub made: std::cell::RefCell<Vec<(String, Vec<std::path::PathBuf>)>>,
    pub functions: HashMap<String, FunctionDef>,
    pub positional_args: Vec<String>,
    pub last_status: i32,
    pub should_exit: Option<i32>,
    pub return_signal: Option<i32>,
    pub loop_signal: Option<LoopSignal>,
    /// Status of the command that failed inside `try`, on its way to `catch`.
    pub fail_signal: Option<i32>,
    /// `set -e`: a failing command ends a script.
    pub errexit: bool,
    /// `set -u`: expanding a variable that is not set is an error.
    pub nounset: bool,
    /// `set -x`: print each command before it runs.
    pub xtrace: bool,
    /// `set -o pipefail`: a pipeline fails if any stage does.
    pub pipefail: bool,
    /// `set -f`: patterns are not matched with file names.
    pub noglob: bool,
    /// `$$`, which a copy of the shell in the background keeps.
    pub pid: u32,
    /// The other options of `set`.
    pub options: Options,
    /// The functions and files that are running.
    pub calls: crate::scriptcmds::Calls,
    /// Builtins that `enable -n` turned off.
    pub disabled: HashSet<String>,
    /// This is a login shell, which `logout` leaves.
    pub login: bool,
    /// What goes into the history instead of the command that is running.
    pub history_text: Option<String>,
    /// The rules of `complete`.
    pub completions: crate::progcomp::Completions,
    /// The keys of `bind`.
    pub bindings: crate::keys::Bindings,
    /// The options of `shopt`.
    pub shopt: crate::shopt::Shopt,
    /// Letters of `declare -i`, `-l` and `-u` by variable name.
    pub attributes: HashMap<String, String>,
    /// Variables that `declare -g` keeps when a function returns.
    pub globals: HashSet<String>,
    /// The directories of `pushd`, without the current one.
    pub dir_stack: Vec<PathBuf>,
    /// A trap is running, and the text of the command that set it off.
    pub in_trap: bool,
    pub trap_command: String,
    /// The line of `set -t`, after which the shell ends.
    pub last_line: usize,
    /// The line of the command that is running, for `$LINENO`.
    pub line: usize,
    /// Process substitutions of the commands now running.
    pub procsubs: Vec<crate::procsub::ProcSub>,
    /// Processes to collect when they end, which no job stands for.
    pub orphans: Vec<crate::jobs::Member>,
    /// Soft resource limits as they were, to put back after `( )`.
    pub changed_limits: Vec<(char, u64)>,
    /// Expanding the current command went wrong, so it must not run.
    pub expand_failed: bool,
    /// That was `${x:?}` or `set -u`, which also end a script.
    pub expand_fatal: bool,
    /// Variables that `readonly` protects.
    pub readonly: HashSet<String>,
    /// Commands of `trap`, by event name.
    pub traps: HashMap<String, String>,
    pub getopts: crate::shellcmds::Getopts,
    /// The file mode mask before `umask` first changed it, for `( )`.
    pub changed_mask: Option<u32>,
    /// How many function calls, and how many `( )` or `$( )`, are running.
    pub function_depth: usize,
    pub subshell_depth: usize,
    /// Process id of the last background job (`$!`).
    pub last_background: Option<u32>,
    /// State of the generator behind `$RANDOM`.
    random: Cell<u64>,
    /// When the shell started, for `$SECONDS`.
    started: Instant,
    /// How many `try` bodies are running.
    pub try_depth: usize,
    /// Above 0 while running something whose failure is being tested, such as
    /// a condition: failures there do not trigger `try` or `set -e`.
    pub unchecked: usize,
    /// Status of the last `$(...)` in the command being expanded.
    pub subst_status: Option<i32>,
    pub jobs: Vec<Job>,
    /// Child handles of background jobs, by job id (kept so they can be polled and waited on).
    pub job_children: HashMap<usize, Vec<crate::jobs::Member>>,
    /// The terminal setup a stopped job had.
    pub job_modes: HashMap<usize, Option<crate::sys::TerminalModes>>,
    pub next_job_id: usize,
    /// Exit statuses of ended background jobs that `wait` has not asked about.
    pub job_statuses: Vec<(Job, i32)>,
    pub history: History,
    pub snapshots: SnapshotStore,
    pub config: Config,
    pub intentshell_home: PathBuf,
    pub last_command: String,
    pub prev_dir: Option<PathBuf>,
    /// The path by which `cd` reached the current directory.
    pub logical_dir: Option<PathBuf>,
    pub script_name: String,
    /// Startup files considered by the last `load_rc` (shown by the `rc` builtin).
    pub rc_report: Vec<crate::rc::RcEntry>,
    /// Hooks by event name (see `crate::hooks`).
    pub hooks: HashMap<String, Vec<crate::hooks::HookEntry>>,
    /// Module-registered `info` providers (see `crate::info`).
    pub providers: HashMap<String, crate::info::ProviderEntry>,
    /// Modules loaded in this shell, in load order.
    pub modules: Vec<crate::modules::ModuleState>,
    /// Commands provided by native (binary) modules: command name -> executable.
    pub native_commands: HashMap<String, std::path::PathBuf>,
    /// The module being loaded right now; things registered meanwhile belong to it.
    pub current_module: Option<String>,
    /// Per-user module directories, most specific first (see `modules::standard_dirs`).
    pub user_module_dirs: Vec<PathBuf>,
    /// System-wide module directories.
    pub system_module_dirs: Vec<PathBuf>,
    /// System-wide config directory (`/etc/ish`, `%ProgramData%\\ish`).
    pub system_dir: Option<PathBuf>,
    /// True while hooks run, so hooks cannot trigger hooks.
    pub in_hook: bool,
    /// When set, every custom hook event that fires is also appended here as
    /// `EVENT<TAB>ARG...` (used by native modules that forward events to their parent shell).
    pub event_sink: Option<std::path::PathBuf>,
}

/// The current directory by the name `logical`, or else that of `PWD` in the
/// environment, if that is still where the shell is.
pub fn current_directory(logical: Option<PathBuf>) -> PathBuf {
    let real = env::current_dir().unwrap_or_else(|_| crate::sys::root_dir());
    let inherited = || env::var_os("PWD").filter(|_| cfg!(unix)).map(PathBuf::from);
    match logical.or_else(inherited) {
        Some(dir)
            if dir.is_absolute()
                && (dir == real || dir.canonicalize().ok() == real.canonicalize().ok()) =>
        {
            dir
        }
        _ => real,
    }
}

/// `list[key]` in its two parts. The key is settled: a name, or a number.
pub fn split_item(name: &str) -> Option<(&str, &str)> {
    let (list, key) = name.strip_suffix(']')?.split_once('[')?;
    crate::parser::is_valid_ident(list).then_some((list, key))
}

impl Shell {
    pub fn new(interactive: bool) -> Self {
        crate::printf::started();
        let intentshell_home = env::var_os("INTENTSHELL_HOME")
            .map(PathBuf::from)
            .or_else(|| crate::sys::home_dir().map(|h| h.join(".intentshell")))
            .unwrap_or_else(|| PathBuf::from(".intentshell"));
        let _ = std::fs::create_dir_all(&intentshell_home);

        let history = History::load(intentshell_home.join("history"));
        let snapshots = SnapshotStore::new(intentshell_home.join("store"));
        let config = Config {
            interactive,
            ..Config::default()
        };

        let mut shell = Self {
            vars: HashMap::new(),
            lists: HashMap::new(),
            keys: HashMap::new(),
            refs: HashMap::new(),
            locals: Vec::new(),
            through_refs: HashSet::new(),
            aliases: HashMap::new(),
            active_aliases: Vec::new(),
            in_startup: false,
            preview: None,
            made: Default::default(),
            functions: HashMap::new(),
            positional_args: Vec::new(),
            last_status: 0,
            should_exit: None,
            return_signal: None,
            loop_signal: None,
            fail_signal: None,
            errexit: false,
            nounset: false,
            xtrace: false,
            pipefail: false,
            noglob: false,
            pid: std::process::id(),
            options: Options::default(),
            last_line: 0,
            calls: Default::default(),
            disabled: HashSet::new(),
            login: false,
            history_text: None,
            completions: Default::default(),
            bindings: Default::default(),
            shopt: Default::default(),
            attributes: HashMap::new(),
            globals: HashSet::new(),
            dir_stack: Vec::new(),
            in_trap: false,
            trap_command: String::new(),
            line: 0,
            procsubs: Vec::new(),
            orphans: Vec::new(),
            changed_limits: Vec::new(),
            expand_failed: false,
            expand_fatal: false,
            readonly: HashSet::new(),
            traps: HashMap::new(),
            getopts: Default::default(),
            changed_mask: None,
            function_depth: 0,
            subshell_depth: 0,
            last_background: None,
            random: Cell::new(random_seed()),
            started: Instant::now(),
            try_depth: 0,
            unchecked: 0,
            subst_status: None,
            jobs: Vec::new(),
            job_children: HashMap::new(),
            job_modes: HashMap::new(),
            next_job_id: 1,
            job_statuses: Vec::new(),
            history,
            snapshots,
            config,
            intentshell_home,
            last_command: String::new(),
            prev_dir: None,
            logical_dir: None,
            script_name: "intentshell".to_string(),
            rc_report: Vec::new(),
            hooks: HashMap::new(),
            providers: HashMap::new(),
            modules: Vec::new(),
            native_commands: HashMap::new(),
            current_module: None,
            in_hook: false,
            event_sink: None,
            user_module_dirs: Vec::new(),
            system_module_dirs: Vec::new(),
            system_dir: None,
        };
        let (user, system, sys_cfg) = crate::modules::standard_dirs(
            crate::modules::Os::current(),
            &crate::modules::Env::from_env(),
        );
        shell.user_module_dirs = user;
        shell.system_module_dirs = system;
        shell.system_dir = sys_cfg;

        // Friendly default aliases
        shell.aliases.insert("ll".to_string(), "files".to_string());
        shell.aliases.insert("..".to_string(), "cd ..".to_string());
        shell
            .aliases
            .insert("...".to_string(), "cd ../..".to_string());

        shell
    }

    /// Load startup files with the default options (see `crate::rc`).
    pub fn load_rc(&mut self) {
        self.load_rc_with(&crate::rc::RcOptions::default());
    }

    pub fn load_rc_with(&mut self, opts: &crate::rc::RcOptions) {
        crate::rc::load(self, opts);
        crate::hooks::run(self, "startup", &[]);
    }

    pub fn cwd(&self) -> PathBuf {
        env::current_dir().unwrap_or_else(|_| crate::sys::root_dir())
    }

    /// The current directory for `$PWD`: by the name of the symbolic links
    /// that led to it.
    pub fn pwd(&self) -> PathBuf {
        current_directory(self.logical_dir.clone())
    }

    pub fn cwd_display(&self) -> String {
        let cwd = self.pwd();
        if let Some(home_path) = crate::sys::home_dir() {
            if let Ok(rel) = cwd.strip_prefix(&home_path) {
                if rel.as_os_str().is_empty() {
                    return "~".to_string();
                }
                return format!("~/{}", rel.display());
            }
        }
        cwd.display().to_string()
    }

    pub fn get_var(&self, name: &str) -> Option<String> {
        match name {
            "?" => Some(self.last_status.to_string()),
            "$" => Some(self.pid.to_string()),
            "#" => Some(self.positional_args.len().to_string()),
            "@" => Some(self.positional_args.join(" ")),
            // `"$*"` joins with the first character of a set `IFS`.
            "*" => Some(self.positional_args.join(&self.separator())),
            "0" => Some(self.script_name.clone()),
            "!" => self.last_background.map(|pid| pid.to_string()),
            "PWD" => Some(self.pwd().to_string_lossy().to_string()),
            _ => {
                if let Some((list, key)) = split_item(name) {
                    return self.get_item(list, key);
                }
                let name = self.resolve(name);
                if let Ok(idx) = name.parse::<usize>() {
                    if idx >= 1 {
                        return self.positional_args.get(idx - 1).cloned();
                    }
                }
                if let Some(v) = self.vars.get(name) {
                    return Some(v.clone());
                }
                env::var(name).ok().or_else(|| self.computed_var(name))
            }
        }
    }

    /// Variables that have a value without being set.
    fn computed_var(&self, name: &str) -> Option<String> {
        match name {
            "RANDOM" => {
                // xorshift64: enough for file names and dice.
                let mut x = self.random.get();
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                self.random.set(x);
                Some((x % 32768).to_string())
            }
            "-" => {
                let flags = [
                    (self.errexit, 'e'),
                    (self.config.interactive, 'i'),
                    (self.nounset, 'u'),
                    (self.xtrace, 'x'),
                    (self.noglob, 'f'),
                    (self.options.allexport, 'a'),
                    (self.options.noclobber, 'C'),
                    (self.options.errtrace, 'E'),
                    (self.options.functrace, 'T'),
                    (self.options.monitor, 'm'),
                    (self.options.physical, 'P'),
                    (self.options.verbose, 'v'),
                    (!self.options.no_hash, 'h'),
                    (self.options.keyword, 'k'),
                    (self.options.privileged, 'p'),
                    (self.options.onecmd, 't'),
                    (self.options.notify, 'b'),
                    (!self.options.no_braces, 'B'),
                    (self.options.histexpand, 'H'),
                ];
                Some(flags.iter().filter(|f| f.0).map(|f| f.1).collect())
            }
            // What `read` uses, so that `old=$IFS` can be put back.
            "IFS" if self.options.sh => Some(" \t\n".to_string()),
            "BASH_COMMAND" if self.in_trap => Some(self.trap_command.clone()),
            "COMP_WORDBREAKS" => Some(crate::progcomp::WORD_BREAKS.to_string()),
            "LINENO" => Some(self.line.to_string()),
            "SECONDS" => Some(self.started.elapsed().as_secs().to_string()),
            "UID" => crate::sys::process_owner().map(|id| id.to_string()),
            "PPID" => crate::sys::parent_id().map(|id| id.to_string()),
            _ => None,
        }
    }

    /// From here on `name` belongs to the function that is running.
    pub fn note_local(&mut self, name: &str) {
        let Some(Some(frame)) = self.locals.last_mut() else {
            return;
        };
        if frame.contains_key(name) {
            return;
        }
        let saved = SavedVar {
            text: self.vars.get(name).cloned(),
            list: self.lists.get(name).cloned(),
            keys: self.keys.get(name).cloned(),
            reference: self.refs.remove(name),
            attributes: self.attributes.remove(name),
            exported: env::var_os(name),
        };
        frame.insert(name.to_string(), saved);
    }

    /// Give a variable back what `note_local` saved.
    pub fn put_back(&mut self, name: &str, saved: SavedVar) {
        fn set<T>(map: &mut HashMap<String, T>, name: &str, value: Option<T>) {
            match value {
                Some(v) => map.insert(name.to_string(), v),
                None => map.remove(name),
            };
        }
        set(&mut self.vars, name, saved.text);
        set(&mut self.lists, name, saved.list);
        set(&mut self.keys, name, saved.keys);
        set(&mut self.refs, name, saved.reference);
        set(&mut self.attributes, name, saved.attributes);
        if env::var_os(name) != saved.exported {
            match saved.exported {
                Some(v) => env::set_var(name, v),
                None => env::remove_var(name),
            }
        }
    }

    /// The variables whose names start with `prefix`, in order.
    pub fn names_with(&self, prefix: &str) -> Vec<String> {
        let mut names: Vec<String> = env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .chain(self.vars.keys().cloned())
            .filter(|name| name.starts_with(prefix) && crate::parser::is_valid_ident(name))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// What `"$*"` puts between the arguments.
    pub fn separator(&self) -> String {
        match self.vars.get("IFS") {
            Some(ifs) => ifs.chars().take(1).collect(),
            None => " ".to_string(),
        }
    }

    pub fn get_list(&self, name: &str) -> Option<&[String]> {
        if name == "@" {
            return Some(&self.positional_args);
        }
        let name = self.resolve(name);
        let set = self.lists.get(name).map(Vec::as_slice);
        set.or_else(|| {
            self.calls
                .list(name)
                .filter(|_| !self.vars.contains_key(name))
        })
    }

    /// The variable that `name` stands for: itself unless `declare -n` said
    /// otherwise.
    pub fn resolve<'a>(&'a self, name: &'a str) -> &'a str {
        let mut name = name;
        // A circle of references ends somewhere in it.
        for _ in 0..8 {
            match self.refs.get(name) {
                Some(other) => name = other,
                None => break,
            }
        }
        name
    }

    /// [`Shell::resolve`] for a variable about to change.
    fn target(&mut self, name: &str) -> String {
        let target = self.resolve(name).to_string();
        if target != name && self.function_depth > 0 {
            self.through_refs.insert(target.clone());
        }
        target
    }

    pub fn is_map(&self, name: &str) -> bool {
        self.keys.contains_key(self.resolve(name))
    }

    /// The letters of `declare` that apply to the variable `name`, or to the
    /// list that `name[index]` is in.
    pub fn flags_of(&self, name: &str) -> String {
        let name = split_item(name).map_or(name, |(list, _)| list);
        let name = self.resolve(name);
        let mut flags = self.attributes.get(name).cloned().unwrap_or_default();
        let (list, map) = (self.get_list(name).is_some(), self.is_map(name));
        for (c, on) in [
            ('A', map),
            ('a', list && !map),
            ('r', self.readonly.contains(name)),
            ('x', std::env::var_os(name).is_some()),
        ] {
            if on {
                flags.push(c);
            }
        }
        flags
    }

    /// Is `name` a builtin that `enable -n` did not turn off?
    pub fn has_builtin(&self, name: &str) -> bool {
        crate::builtins::is_builtin(name) && !self.disabled.contains(name)
    }

    /// The keys of a list: names for one of `declare -A`, else 0, 1, 2, ...
    pub fn list_keys(&self, name: &str) -> Vec<String> {
        match (self.keys.get(self.resolve(name)), self.get_list(name)) {
            (Some(keys), _) => keys.clone(),
            (None, Some(items)) => (0..items.len()).map(|i| i.to_string()).collect(),
            (None, None) => self.get_var(name).map(|_| "0".into()).into_iter().collect(),
        }
    }

    /// Where the item `key` is, which is a name or a number.
    fn place(&self, name: &str, key: &str) -> Option<usize> {
        if let Some(keys) = self.keys.get(self.resolve(name)) {
            return keys.iter().position(|k| k == key);
        }
        let len = match self.get_list(name) {
            Some(items) => items.len(),
            None => usize::from(self.get_var(name).is_some()),
        };
        let at: i64 = key.trim().parse().ok()?;
        let at = if at < 0 { at + len as i64 } else { at };
        usize::try_from(at).ok()
    }

    fn get_item(&self, name: &str, key: &str) -> Option<String> {
        let at = self.place(name, key)?;
        match self.get_list(name) {
            Some(items) => items.get(at).cloned(),
            None => self.get_var(name).filter(|_| at == 0),
        }
    }

    /// Set one item. A list grows as far as it has to, with empty items.
    fn set_item(&mut self, name: &str, key: &str, value: &str) {
        let name = self.target(name);
        if self.is_protected(&name) {
            return;
        }
        let value = self.converted(&name, value);
        let mut items = match self.get_list(&name) {
            Some(items) => items.to_vec(),
            None => self.get_var(&name).into_iter().collect(),
        };
        let mut keys = self.keys.get(&name).cloned();
        let at = match (self.place(&name, key), &mut keys) {
            (Some(at), _) if at < 1 << 24 => at,
            (None, Some(keys)) => {
                keys.push(key.to_string());
                items.len()
            }
            _ => {
                errln!("intentshell: {name}[{key}]: there is no such place");
                self.expand_failed = true;
                return;
            }
        };
        if items.len() <= at {
            items.resize(at + 1, String::new());
        }
        items[at] = value;
        self.store_list(&name, items, keys);
    }

    /// Give a list all its items, and its keys if it has names.
    fn store_list(&mut self, name: &str, items: Vec<String>, keys: Option<Vec<String>>) {
        self.store(name, items.join(" "));
        self.lists.insert(name.to_string(), items);
        if let Some(keys) = keys {
            self.keys.insert(name.to_string(), keys);
        }
    }

    /// `declare -A NAME`: a list with names as keys, empty unless it is one.
    pub fn make_map(&mut self, name: &str) {
        let name = self.target(name);
        if !self.keys.contains_key(&name) && !self.is_protected(&name) {
            self.store_list(&name, Vec::new(), Some(Vec::new()));
        }
    }

    /// For `name+=value` as an argument of `export` and the like: the name
    /// without the `+`, and the old value with the new one behind it.
    pub fn appending<'a>(&self, name: &'a str, value: &str) -> (&'a str, String) {
        match name.strip_suffix('+') {
            Some(name) => (name, self.get_var(name).unwrap_or_default() + value),
            None => (name, value.to_string()),
        }
    }

    pub fn set_list(&mut self, name: &str, items: Vec<String>) {
        let name = self.target(name);
        if self.preview.is_some() || self.is_protected(&name) {
            return;
        }
        self.store_list(&name, items, None);
    }

    /// Is `name` readonly? Then say so and make the command fail, which ends
    /// a script.
    fn is_protected(&mut self, name: &str) -> bool {
        let protected = self.readonly.contains(name);
        if protected {
            errln!("intentshell: {name}: readonly variable");
            self.expand_failed = true;
            self.expand_fatal = true;
        }
        protected
    }

    pub fn set_var(&mut self, name: &str, value: &str) {
        if self.preview.is_some() {
            return;
        }
        if let Some((list, key)) = split_item(name) {
            self.set_item(list, key, value);
            return;
        }
        let name = self.target(name);
        if self.is_protected(&name) {
            return;
        }
        let value = self.converted(&name, value);
        self.store(&name, value);
    }

    fn store(&mut self, name: &str, value: String) {
        self.lists.remove(name);
        self.keys.remove(name);
        let export =
            self.options.allexport && crate::parser::is_valid_ident(name) && !value.contains('\0');
        if export || env::var_os(name).is_some() {
            env::set_var(name, &value);
            self.apply_setting(name);
        }
        self.vars.insert(name.to_string(), value);
    }

    /// `value` as `declare -i`, `-l` or `-u` want it for this variable.
    fn converted(&mut self, name: &str, value: &str) -> String {
        let mut value = value.to_string();
        for c in self
            .attributes
            .get(name)
            .cloned()
            .unwrap_or_default()
            .chars()
        {
            value = match c {
                'u' => value.to_uppercase(),
                'l' => value.to_lowercase(),
                _ if value.trim().is_empty() => "0".to_string(),
                _ => match crate::arith::eval(self, &value) {
                    Ok(n) => n.to_string(),
                    Err(e) => {
                        errln!("intentshell: {name}: {e}");
                        self.expand_failed = true;
                        value
                    }
                },
            };
        }
        value
    }

    pub fn export_var(&mut self, name: &str, value: Option<&str>) {
        if value.is_some() && self.is_protected(name) {
            return;
        }
        let val = match value {
            Some(v) => {
                self.lists.remove(name);
                self.converted(name, v)
            }
            None => self.vars.get(name).cloned().unwrap_or_default(),
        };
        self.vars.insert(name.to_string(), val.clone());
        env::set_var(name, val);
        self.apply_setting(name);
    }

    /// The shell reads `INTENTSHELL_*` before the startup files. One that a
    /// startup file exports takes effect here.
    fn apply_setting(&mut self, name: &str) {
        if !self.in_startup || !name.starts_with("INTENTSHELL_") {
            return;
        }
        let now = Config::default();
        match name {
            "INTENTSHELL_AUTO_SNAP" => self.config.auto_snapshot = now.auto_snapshot,
            "INTENTSHELL_SNAP_MAX_MB" => {
                self.config.auto_snapshot_max_bytes = now.auto_snapshot_max_bytes;
            }
            "INTENTSHELL_AUTO_INTENT" => self.config.auto_intent = now.auto_intent,
            "INTENTSHELL_LLM_PROVIDER" => self.config.llm_provider = now.llm_provider,
            "INTENTSHELL_LLM_MODEL" => self.config.llm_model = now.llm_model,
            "INTENTSHELL_LLM_URL" => self.config.llm_url = now.llm_url,
            "INTENTSHELL_THEME" => crate::theme::init_from_env(),
            // The others are read when they are needed.
            _ => {}
        }
    }

    /// Programs no longer get the variable; the shell keeps it.
    pub fn unexport_var(&mut self, name: &str) {
        if let Ok(value) = env::var(name) {
            self.vars.entry(name.to_string()).or_insert(value);
        }
        env::remove_var(name);
    }

    pub fn unset_var(&mut self, name: &str) {
        if let Some((list, key)) = split_item(name) {
            let list = self.target(list);
            let at = self.place(&list, key);
            if self.is_protected(&list) {
                return;
            }
            let mut items = self.get_list(&list).map(<[_]>::to_vec).unwrap_or_default();
            if let Some(at) = at.filter(|at| *at < items.len()) {
                items.remove(at);
                let mut keys = self.keys.get(&list).cloned();
                if let Some(keys) = &mut keys {
                    keys.remove(at);
                }
                self.store_list(&list, items, keys);
            }
            return;
        }
        let name = &self.target(name);
        if self.is_protected(name) {
            return;
        }
        self.vars.remove(name);
        self.lists.remove(name);
        self.keys.remove(name);
        self.attributes.remove(name);
        env::remove_var(name);
    }

    /// Is something unwinding the evaluator (`exit`, `return`, a failure on
    /// its way to `catch`, a pipe whose reader is gone, or Ctrl-C at the
    /// prompt)?
    pub fn unwinding(&self) -> bool {
        self.should_exit.is_some()
            || self.return_signal.is_some()
            || self.fail_signal.is_some()
            || crate::ioctx::pipe_closed()
            || crate::sys::interrupted()
    }

    pub fn git_branch(&self) -> Option<String> {
        if !self.config.show_git_branch {
            return None;
        }
        let mut dir = self.cwd();
        loop {
            let head = dir.join(".git").join("HEAD");
            if head.is_file() {
                let content = std::fs::read_to_string(head).ok()?;
                let trimmed = content.trim();
                if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
                    return Some(branch.to_string());
                }
                return Some(trimmed.chars().take(7).collect());
            }
            if !dir.pop() {
                break;
            }
        }
        None
    }

    pub fn reap_jobs(&mut self) -> Vec<Job> {
        let (finished, stopped) = self.poll_jobs();
        for job in stopped {
            errln!("[{}]+ Stopped  {}", job.id, job.command);
        }
        finished
    }

    /// The jobs that ended, and those that stopped, since the last time.
    pub fn poll_jobs(&mut self) -> (Vec<Job>, Vec<Job>) {
        let mut finished = Vec::new();
        let mut stopped = Vec::new();
        for job in &mut self.jobs {
            if !job.running {
                continue;
            }
            let status = match self.job_children.get_mut(&job.id) {
                Some(members) => match crate::jobs::poll(members, false) {
                    crate::jobs::State::Done(status) => status,
                    crate::jobs::State::Stopped => {
                        if !job.stopped {
                            job.stopped = true;
                            stopped.push(job.clone());
                        }
                        continue;
                    }
                    crate::jobs::State::Running => continue,
                },
                None => 127,
            };
            self.job_children.remove(&job.id);
            job.running = false;
            finished.push(job.clone());
            self.job_statuses.push((job.clone(), status));
        }
        // Only so many are kept for `wait`.
        let extra = self.job_statuses.len().saturating_sub(100);
        self.job_statuses.drain(..extra);
        self.jobs.retain(|j| j.running);
        (finished, stopped)
    }

    pub fn find_executable(cmd: &str) -> Option<PathBuf> {
        if crate::sys::is_path_like(cmd) {
            let p = PathBuf::from(cmd);
            if is_executable(&p) {
                return Some(p);
            }
            return None;
        }
        Self::find_in(cmd, &env::var_os("PATH")?)
    }

    /// The program that the system came with, for `command -p`.
    pub fn find_standard(cmd: &str) -> Option<PathBuf> {
        if cfg!(windows) || crate::sys::is_path_like(cmd) {
            return Self::find_executable(cmd);
        }
        Self::find_in(cmd, "/usr/bin:/bin:/usr/sbin:/sbin".as_ref())
    }

    fn find_in(cmd: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
        for dir in env::split_paths(path) {
            for candidate in crate::sys::executable_candidates(&dir, cmd) {
                if is_executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
        None
    }
}

/// Never zero, which xorshift would stay at.
fn random_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    (nanos ^ (u64::from(std::process::id()) << 32)) | 1
}

pub fn is_executable(path: &std::path::Path) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) => crate::sys::is_executable(path, &meta),
        Err(_) => false,
    }
}
