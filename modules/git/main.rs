//! `ish-module-git`: the native `git` module for IntentShell (command `gx`).
//!
//! Looks after local git repositories: status, safe commits (with a scan for
//! secrets, huge files and conflict markers), sync, undo and recovery through
//! safety backups, cleanup, health checks, releases, worktrees and many
//! repositories at once. Everything calls the ordinary `git` binary; the
//! module only adds safety nets and shortcuts. It never shadows `git`.
//!
//! Native module protocol: `BIN --ish-manifest`, then `BIN gx ARGS`,
//! `BIN --ish-info git` (key=value facts) and `BIN --ish-hook prompt`.
//! Events and shell-side effects go through `$ISH_EVENT_FILE`.
//!
//! Settings: GX_MAX_MB (5), GX_KEEP_BACKUPS (30), GX_STASH_DAYS (30),
//! GX_BIG_REPO_MB (500), GX_PROTECTED ("main master"), GX_BASE.
//!
//! Events fired: gx:saved SHA BRANCH, gx:synced BRANCH, gx:cleaned COUNT,
//! gx:released TAG, gx:backup ID LABEL, gx:restored ID.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

macro_rules! pr {
    ($($a:tt)*) => {{ let _ = writeln!(std::io::stdout(), $($a)*); }};
}
macro_rules! epr {
    ($($a:tt)*) => {{ let _ = writeln!(std::io::stderr(), $($a)*); }};
}

fn err(msg: &str) {
    epr!("gx: {msg}");
}

fn env_num(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

// ---------------------------------------------------------------- git calls --

fn base_cmd(args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.args(args);
    c
}

/// stdout of a successful git call, trailing newlines removed (like `$(...)`).
fn out(args: &[&str]) -> Option<String> {
    let o = base_cmd(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !o.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&o.stdout)
            .trim_end_matches('\n')
            .to_string(),
    )
}

/// stdout whatever the status.
fn out_s(args: &[&str]) -> String {
    base_cmd(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim_end_matches('\n')
                .to_string()
        })
        .unwrap_or_default()
}

fn ok(args: &[&str]) -> bool {
    base_cmd(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Run with the terminal's stdio; returns the exit status.
fn run(args: &[&str]) -> i32 {
    base_cmd(args)
        .status()
        .map(|s| s.code().unwrap_or(1))
        .unwrap_or(127)
}

fn run_quiet(args: &[&str]) -> i32 {
    base_cmd(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.code().unwrap_or(1))
        .unwrap_or(127)
}

fn lines(s: &str) -> Vec<String> {
    s.lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn count_lines(s: &str) -> usize {
    if s.is_empty() {
        0
    } else {
        s.lines().count()
    }
}

/// Ask the shell to fire a custom event after this command ends.
fn event(name: &str, args: &[&str]) {
    if let Ok(f) = std::env::var("ISH_EVENT_FILE") {
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(f) {
            let _ = writeln!(
                file,
                "{}",
                std::iter::once(name)
                    .chain(args.iter().copied())
                    .collect::<Vec<_>>()
                    .join("\t")
            );
        }
    }
}

/// Ask the shell to run an `ish` script line after this command ends.
fn shell_script(line: &str) {
    if let Ok(f) = std::env::var("ISH_EVENT_FILE") {
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(f) {
            let _ = writeln!(file, "!{line}");
        }
    }
}

fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

// ------------------------------------------------------------------ settings --

struct Gx {
    dry: bool,
    force: bool,
    yes: bool,
    max_mb: u64,
    keep_backups: u64,
    stash_days: u64,
    big_repo_mb: u64,
    protected: String,
}

impl Gx {
    fn new() -> Gx {
        Gx {
            dry: false,
            force: false,
            yes: false,
            max_mb: env_num("GX_MAX_MB", 5),
            keep_backups: env_num("GX_KEEP_BACKUPS", 30),
            stash_days: env_num("GX_STASH_DAYS", 30),
            big_repo_mb: env_num("GX_BIG_REPO_MB", 500),
            protected: std::env::var("GX_PROTECTED")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "main master".into()),
        }
    }
}

// ------------------------------------------------------------------ helpers --

fn need_repo() -> bool {
    if !ok(&["rev-parse", "--is-inside-work-tree"]) {
        err("not inside a git repository");
        return false;
    }
    true
}

fn branch() -> String {
    out(&["symbolic-ref", "--short", "-q", "HEAD"]).unwrap_or_default()
}
fn gitdir() -> String {
    out_s(&["rev-parse", "--absolute-git-dir"])
}
fn changes() -> usize {
    count_lines(&out_s(&["status", "--porcelain"]))
}
fn has_upstream() -> bool {
    ok(&["rev-parse", "-q", "--verify", "@{u}"])
}
fn has_commits() -> bool {
    ok(&["rev-parse", "-q", "--verify", "HEAD"])
}

/// merge, rebase, cherry-pick, revert or bisect in progress? Its name, or "".
fn operation() -> String {
    let gd = PathBuf::from(gitdir());
    if gd.join("MERGE_HEAD").exists() {
        "merge"
    } else if gd.join("rebase-merge").is_dir() || gd.join("rebase-apply").is_dir() {
        "rebase"
    } else if gd.join("CHERRY_PICK_HEAD").exists() {
        "cherry-pick"
    } else if gd.join("REVERT_HEAD").exists() {
        "revert"
    } else if gd.join("BISECT_LOG").exists() {
        "bisect"
    } else {
        ""
    }
    .to_string()
}

/// The branch other branches are compared with: GX_BASE, origin's HEAD, main, master...
fn base() -> String {
    if let Ok(b) = std::env::var("GX_BASE") {
        if !b.is_empty() {
            return b;
        }
    }
    let b = out_s(&["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"]);
    let b = b.strip_prefix("origin/").unwrap_or(&b).to_string();
    if !b.is_empty() {
        return b;
    }
    for c in ["main", "master", "trunk", "develop"] {
        if ok(&[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{c}"),
        ]) {
            return c.into();
        }
    }
    branch()
}

fn is_protected(g: &Gx, b: &str) -> bool {
    g.protected.split_whitespace().any(|p| p == b)
}

fn conflict_count() -> usize {
    out_s(&["status", "--porcelain"])
        .lines()
        .filter(|l| {
            ["UU", "AA", "DD", "AU", "UA", "DU", "UD"]
                .iter()
                .any(|p| l.starts_with(p))
        })
        .count()
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `YYYYmmdd-HHMMSS` (UTC, so backup names sort in time order everywhere).
fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs() as i64;
    let (y, m, d) = civil_from_days(secs.div_euclid(86400));
    let t = secs.rem_euclid(86400);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        t / 3600,
        (t % 3600) / 60,
        t % 60
    )
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs() as i64
}

// ------------------------------------------------------- safety backups, undo --

fn backup_refs() -> Vec<String> {
    // newest first, without the -wip companions
    lines(&out_s(&[
        "for-each-ref",
        "--sort=-refname",
        "--format=%(refname)",
        "refs/ish/backup",
    ]))
    .into_iter()
    .filter(|r| !r.ends_with("-wip"))
    .collect()
}

/// Record a backup of HEAD and uncommitted work; returns its id ("" when dry or no commits).
fn backup(g: &Gx, label: &str) -> String {
    if g.dry || !has_commits() {
        return String::new();
    }
    let ts = timestamp();
    let prefix = format!("refs/ish/backup/{ts}-");
    let seq = backup_refs()
        .iter()
        .filter(|r| r.starts_with(&prefix))
        .count();
    let id = format!("{ts}-{:02}-{label}", seq + 1);
    run_quiet(&["update-ref", &format!("refs/ish/backup/{id}"), "HEAD"]);
    let w = out_s(&["stash", "create", &format!("gx backup {id}")]);
    if !w.is_empty() {
        run_quiet(&["update-ref", &format!("refs/ish/backup/{id}-wip"), &w]);
    }
    for r in backup_refs().into_iter().skip(g.keep_backups as usize) {
        run_quiet(&["update-ref", "-d", &r]);
        run_quiet(&["update-ref", "-d", &format!("{r}-wip")]);
    }
    event("gx:backup", &[&id, label]);
    shell_script(&format!("export GX_LAST_BACKUP={}", sq(&id)));
    id
}

fn cmd_backups() -> i32 {
    if !need_repo() {
        return 1;
    }
    for r in backup_refs() {
        let id = r.strip_prefix("refs/ish/backup/").unwrap_or(&r);
        let sha = out_s(&["rev-parse", "--short", &r]);
        let subj = out_s(&["log", "-1", "--format=%s", &r]);
        let w = if ok(&["show-ref", "--verify", "--quiet", &format!("{r}-wip")]) {
            "  +uncommitted changes"
        } else {
            ""
        };
        pr!("{id}  {sha}  {subj}{w}");
    }
    0
}

fn cmd_restore(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let mut id = a.first().cloned().unwrap_or_default();
    if id.is_empty() {
        err("usage: gx restore ID|latest   (list them with: gx backups)");
        return 1;
    }
    if id == "latest" {
        id = backup_refs()
            .first()
            .map(|r| r.strip_prefix("refs/ish/backup/").unwrap_or(r).to_string())
            .unwrap_or_default();
    }
    if id.is_empty()
        || !ok(&[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/ish/backup/{id}"),
        ])
    {
        err(&format!(
            "no such backup: {id} (list them with: gx backups)"
        ));
        return 1;
    }
    let op = operation();
    if !op.is_empty() {
        err(&format!(
            "a {op} is in progress; finish or abort it first (gx conflicts)"
        ));
        return 1;
    }
    backup(g, "before-restore");
    run_quiet(&["reset", "--hard", &format!("refs/ish/backup/{id}")]);
    let wip = format!("refs/ish/backup/{id}-wip");
    if ok(&["show-ref", "--verify", "--quiet", &wip]) {
        if run_quiet(&["stash", "apply", "--index", &wip]) == 0 {
            pr!("gx: restored {id} (commits and uncommitted changes)");
        } else {
            run_quiet(&["stash", "apply", &wip]);
            pr!(
                "gx: restored {id} (uncommitted changes applied without the staged/unstaged split)"
            );
        }
    } else {
        pr!("gx: restored {id}");
    }
    event("gx:restored", &[&id]);
    0
}

fn cmd_undo(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let what = a.first().map(String::as_str).unwrap_or("");
    if what == "reflog" || what == "log" {
        let n = a.get(1).cloned().unwrap_or_else(|| "20".into());
        run(&[
            "reflog",
            "-n",
            &n,
            "--format=%C(yellow)%h%C(reset) %gd  %gs  %C(dim)%cr%C(reset)",
        ]);
        pr!("");
        pr!("go back to one with: gx undo to HEAD@{{N}}");
        return 0;
    }
    if what == "to" {
        let r = a.get(1).cloned().unwrap_or_default();
        if r.is_empty() {
            err("usage: gx undo to REF   (see: gx undo reflog)");
            return 1;
        }
        if !ok(&["rev-parse", "-q", "--verify", &format!("{r}^{{commit}}")]) {
            err(&format!("not a commit: {r}"));
            return 1;
        }
        let id = backup(g, "undo-to");
        run_quiet(&["reset", "--hard", &r]);
        pr!(
            "gx: moved {} to {} (backup {id}, undo with: gx restore {id})",
            branch(),
            out_s(&["rev-parse", "--short", "HEAD"])
        );
        return 0;
    }
    let n = if !what.is_empty() && what != "commit" {
        what.to_string()
    } else {
        "1".to_string()
    };
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
        err("usage: gx undo [N | reflog | to REF]");
        return 1;
    }
    if !has_commits() {
        err("no commits to undo");
        return 1;
    }
    if !ok(&["rev-parse", "-q", "--verify", &format!("HEAD~{n}")]) {
        err(&format!("fewer than {n} commits to undo"));
        return 1;
    }
    if g.dry {
        pr!("would undo the last {n} commit(s), keeping their changes staged:");
        run(&["log", "-n", &n, "--format=  %h %s"]);
        return 0;
    }
    let id = backup(g, "undo");
    run(&["log", "-n", &n, "--format=  undone: %h %s"]);
    run_quiet(&["reset", "--soft", &format!("HEAD~{n}")]);
    pr!("gx: the changes are staged again (backup {id}; redo with: gx restore {id})");
    0
}

fn cmd_discard(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    if a.is_empty() {
        err("usage: gx discard FILE...   (a backup is taken first: gx restore latest)");
        return 1;
    }
    if g.dry {
        pr!("would discard changes in: {}", a.join(" "));
        return 0;
    }
    if !has_commits() {
        err("there are no commits yet, so there is nothing to go back to");
        return 1;
    }
    let id = backup(g, "discard");
    let failed = a
        .iter()
        .filter(|f| run(&["checkout", "HEAD", "--", f]) != 0)
        .map(String::as_str)
        .collect::<Vec<_>>();
    if failed.len() < a.len() {
        pr!("gx: discarded (backup {id}; get it back with: gx restore {id})");
    }
    if !failed.is_empty() {
        err(&format!(
            "not discarded (no committed version to go back to): {}",
            failed.join(" ")
        ));
        return 1;
    }
    0
}

fn cmd_lost() -> i32 {
    if !need_repo() {
        return 1;
    }
    let mut found = false;
    for l in lines(&out_s(&["fsck", "--no-reflogs", "--lost-found"])) {
        if let Some(sha) = l.strip_prefix("dangling commit ") {
            run(&["log", "-1", "--format=%h  %ci  %s", sha]);
            found = true;
        }
    }
    if !found {
        pr!("gx: nothing lost (no unreachable commits)");
    }
    0
}

fn cmd_recover(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let Some(sha) = a.first() else {
        err("usage: gx recover SHA [BRANCH]   (find SHAs with: gx lost, gx undo reflog)");
        return 1;
    };
    let name = a
        .get(1)
        .cloned()
        .unwrap_or_else(|| format!("recovered-{sha}"));
    if !ok(&["rev-parse", "-q", "--verify", &format!("{sha}^{{commit}}")]) {
        err(&format!("not a commit: {sha}"));
        return 1;
    }
    if g.dry {
        pr!("would create branch {name} at {sha}");
        return 0;
    }
    run(&["branch", &name, sha]);
    pr!(
        "gx: created branch {name} at {}",
        out_s(&["rev-parse", "--short", sha])
    );
    0
}

fn cmd_amend(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    if !has_commits() {
        err("no commit to amend");
        return 1;
    }
    if has_upstream() && out_s(&["rev-list", "--count", "@{u}..HEAD"]) == "0" && !g.force {
        err("the last commit is already pushed; amending it rewrites shared history (use --force to do it anyway)");
        return 1;
    }
    if g.dry {
        pr!(
            "would amend the last commit ({})",
            out_s(&["log", "-1", "--format=%h %s"])
        );
        return 0;
    }
    let id = backup(g, "amend");
    match a.first() {
        Some(m) => run(&["commit", "--amend", "-m", m]),
        None => run(&["commit", "--amend", "--no-edit"]),
    };
    pr!("gx: amended (backup {id})");
    0
}

// ------------------------------------------------------------------- status --

fn cmd_status(a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let top = out_s(&["rev-parse", "--show-toplevel"]);
    let mut b = branch();
    if b.is_empty() {
        b = format!("(detached at {})", out_s(&["rev-parse", "--short", "HEAD"]));
    }
    let (mut up, mut ahead, mut behind) = (String::new(), 0u64, 0u64);
    if has_upstream() {
        up = out_s(&["rev-parse", "--abbrev-ref", "@{u}"]);
        let lr = out_s(&["rev-list", "--left-right", "--count", "@{u}...HEAD"]);
        let mut it = lr.split_whitespace().map(|x| x.parse::<u64>().unwrap_or(0));
        behind = it.next().unwrap_or(0);
        ahead = it.next().unwrap_or(0);
    }
    let porcelain = out_s(&["status", "--porcelain"]);
    let staged = porcelain
        .lines()
        .filter(|l| l.starts_with(['M', 'A', 'D', 'R', 'C']))
        .count();
    let modified = porcelain
        .lines()
        .filter(|l| matches!(l.chars().nth(1), Some('M') | Some('D')))
        .count();
    let untracked = porcelain.lines().filter(|l| l.starts_with("??")).count();
    let conflicts = conflict_count();
    let stashes = count_lines(&out_s(&["stash", "list"]));
    let op = operation();
    if a.first().map(String::as_str) == Some("--json") {
        pr!(
            "{{\"repo\":\"{top}\",\"branch\":\"{b}\",\"upstream\":\"{up}\",\"ahead\":{ahead},\"behind\":{behind},\"staged\":{staged},\"modified\":{modified},\"untracked\":{untracked},\"conflicts\":{conflicts},\"stashes\":{stashes},\"operation\":\"{op}\"}}"
        );
        return 0;
    }
    pr!("repo       {top}");
    if !up.is_empty() {
        pr!("branch     {b}  ->  {up}  (ahead {ahead}, behind {behind})");
    } else {
        pr!("branch     {b}  (no upstream)");
    }
    if has_commits() {
        pr!(
            "last       {}",
            out_s(&["log", "-1", "--format=%h %s (%cr)"])
        );
    }
    pr!("changes    {staged} staged, {modified} modified, {untracked} untracked");
    if conflicts != 0 {
        pr!("conflicts  {conflicts} file(s): run gx conflicts");
    }
    if stashes != 0 {
        pr!("stashes    {stashes}");
    }
    if !op.is_empty() {
        pr!("in progress {op}: finish it with gx conflicts continue, or give up with gx conflicts abort");
    }
    if conflicts != 0 {
        pr!("next       resolve the conflicts: gx conflicts");
    } else if staged != 0 || modified != 0 || untracked != 0 {
        pr!("next       gx save \"message\" --all");
    } else if ahead != 0 {
        pr!("next       gx push   (or gx sync --push)");
    } else if behind != 0 {
        pr!("next       gx sync");
    }
    0
}

fn cmd_log(a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let n = a.first().cloned().unwrap_or_else(|| "15".into());
    run(&[
        "log",
        "-n",
        &n,
        "--graph",
        "--decorate=short",
        "--format=%C(yellow)%h%C(reset) %s %C(dim)(%an, %cr)%C(reset)%C(auto)%d%C(reset)",
    ])
}

// ---------------------------------------------------------- the staged scan --

/// One finding: (kind, file, detail).
type Finding = (String, String, String);

fn all_alnum(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Does `hay` contain `prefix` followed by at least `min` chars of the class?
fn has_run(hay: &str, prefix: &str, min: usize, exact: bool, class: impl Fn(char) -> bool) -> bool {
    let mut from = 0;
    while let Some(i) = hay[from..].find(prefix) {
        let rest = &hay[from + i + prefix.len()..];
        let n = rest.chars().take_while(|c| class(*c)).count();
        if (exact && n >= min) || (!exact && n >= min) {
            return true;
        }
        from += i + prefix.len();
    }
    false
}

fn is_private_key(l: &str) -> bool {
    let mut from = 0;
    while let Some(i) = l[from..].find("-----BEGIN ") {
        let rest = &l[from + i + 11..];
        if rest.starts_with("PRIVATE KEY-----") {
            return true;
        }
        let word = rest.chars().take_while(|c| c.is_ascii_uppercase()).count();
        if word > 0 && rest[word..].starts_with(" PRIVATE KEY-----") {
            return true;
        }
        from += i + 11;
    }
    false
}

fn is_aws(l: &str) -> bool {
    let mut from = 0;
    while let Some(i) = l[from..].find("AKIA") {
        let rest = &l[from + i + 4..];
        let n = rest
            .chars()
            .take(16)
            .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            .count();
        if n == 16 {
            return true;
        }
        from += i + 4;
    }
    false
}

fn is_github(l: &str) -> bool {
    for p in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        if has_run(l, p, 36, false, |c| c.is_ascii_alphanumeric()) {
            return true;
        }
    }
    false
}

fn is_slack(l: &str) -> bool {
    for p in ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"] {
        if has_run(l, p, 10, false, |c| c.is_ascii_alphanumeric() || c == '-') {
            return true;
        }
    }
    false
}

fn is_sk(l: &str) -> bool {
    has_run(l, "sk-", 20, false, |c| {
        c.is_ascii_alphanumeric() || c == '_' || c == '-'
    })
}

/// (api[_-]?key|secret|pass(wor)?d|token)[A-Za-z0-9_]*\s*[:=]\s*["'][^"' ]{8,}["']  (letters in any case)
fn is_credential(l: &str) -> bool {
    let low = l.to_ascii_lowercase();
    let b = low.as_bytes();
    let try_after = |mut i: usize| -> bool {
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        // The class run is greedy, but `\s*[:=]` may also start earlier-never, since [:=] is not in the class.
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || (b[i] != b':' && b[i] != b'=') {
            return false;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || (b[i] != b'"' && b[i] != b'\'') {
            return false;
        }
        i += 1;
        let n = b[i..]
            .iter()
            .take_while(|c| **c != b'"' && **c != b'\'' && **c != b' ')
            .count();
        n >= 8 && i + n < b.len() && (b[i + n] == b'"' || b[i + n] == b'\'')
    };
    for (i, _) in low.char_indices() {
        let rest = &low[i..];
        let mut ends: Vec<usize> = vec![];
        if let Some(r) = rest.strip_prefix("api") {
            let r = r.strip_prefix(['_', '-']).unwrap_or(r);
            if r.starts_with("key") {
                ends.push(rest.len() - r.len() + 3);
            }
        }
        if rest.starts_with("secret") {
            ends.push(6);
        }
        if rest.starts_with("passd") {
            ends.push(5);
        }
        if rest.starts_with("password") {
            ends.push(8);
        }
        if rest.starts_with("token") {
            ends.push(5);
        }
        if ends.iter().any(|e| try_after(i + e)) {
            return true;
        }
    }
    false
}

fn is_marker(l: &str) -> bool {
    for m in ["<<<<<<<", ">>>>>>>"] {
        if let Some(r) = l.strip_prefix(m) {
            if r.is_empty() || r.starts_with(' ') {
                return true;
            }
        }
    }
    false
}

fn sensitive_name(b: &str) -> bool {
    let exact = [
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        ".netrc",
        ".npmrc",
        ".pypirc",
        "credentials",
        "credentials.json",
    ];
    let hit = b == ".env"
        || b.starts_with(".env.")
        || [".pem", ".p12", ".pfx", ".key", ".keystore", ".jks"]
            .iter()
            .any(|e| b.ends_with(e))
        || exact.contains(&b);
    hit && ![".example", ".sample", ".template"]
        .iter()
        .any(|e| b.ends_with(e))
}

/// Look at what is staged: one finding per issue, sorted and de-duplicated.
fn scan(max_mb: u64) -> Vec<Finding> {
    let mut set: BTreeSet<String> = BTreeSet::new();
    let mut add = |k: &str, f: &str, d: &str| {
        set.insert(format!("{k}|{f}|{d}"));
    };
    let names = lines(&out_s(&[
        "diff",
        "--cached",
        "--name-only",
        "--diff-filter=AM",
    ]));
    for f in &names {
        let b = Path::new(f)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if sensitive_name(&b) {
            add("file", f, "looks like a credentials file");
        }
    }
    for f in &names {
        let sz: u64 = out_s(&["cat-file", "-s", &format!(":{f}")])
            .trim()
            .parse()
            .unwrap_or(0);
        if sz > max_mb * 1024 * 1024 {
            add(
                "large",
                f,
                &format!(
                    "{} MB (limit {max_mb} MB; set GX_MAX_MB to change)",
                    sz / 1024 / 1024
                ),
            );
        }
    }
    let diff = base_cmd(&["diff", "--cached", "-U0", "--no-color", "--no-ext-diff"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let mut file = String::new();
    for l in diff.lines() {
        if let Some(f) = l.strip_prefix("+++ b/") {
            file = f.to_string();
            continue;
        }
        if l.starts_with("+++ ") {
            continue;
        }
        let Some(t) = l.strip_prefix('+') else {
            continue;
        };
        if is_marker(t) {
            add("marker", &file, "conflict marker left in the file");
        }
        if is_private_key(t) {
            add("key", &file, "private key");
        }
        if is_aws(t) {
            add("secret", &file, "AWS access key id");
        }
        if is_github(t) {
            add("secret", &file, "GitHub token");
        }
        if is_slack(t) {
            add("secret", &file, "Slack token");
        }
        if is_sk(t) {
            add("secret", &file, "API key (sk-...)");
        }
        if is_credential(t) {
            add("secret", &file, "hard-coded credential");
        }
    }
    let _ = all_alnum;
    set.into_iter()
        .map(|s| {
            let mut p = s.splitn(3, '|');
            (
                p.next().unwrap_or("").into(),
                p.next().unwrap_or("").into(),
                p.next().unwrap_or("").into(),
            )
        })
        .collect()
}

// ------------------------------------------------------------------ safe commit --

fn cmd_save(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let (mut msg, mut all, mut tracked, mut auto, mut push, mut want_msg) =
        (String::new(), false, false, false, false, false);
    for x in a {
        if want_msg {
            msg = x.clone();
            want_msg = false;
        } else if x == "--all" || x == "-a" {
            all = true;
        } else if x == "--tracked" || x == "-u" {
            tracked = true;
        } else if x == "--auto" {
            auto = true;
        } else if x == "--push" {
            push = true;
        } else if x == "-m" {
            want_msg = true;
        } else {
            msg = x.clone();
        }
    }
    let op = operation();
    if !op.is_empty() && op != "merge" && op != "cherry-pick" && op != "revert" {
        err(&format!("a {op} is in progress; use gx conflicts continue"));
        return 1;
    }
    if conflict_count() != 0 {
        err("unresolved conflicts; resolve them first (gx conflicts)");
        return 1;
    }
    if out_s(&["config", "user.name"]).is_empty() || out_s(&["config", "user.email"]).is_empty() {
        err("git does not know who you are. Run: git config --global user.name \"Your Name\" and git config --global user.email you@example.com");
        return 1;
    }
    if g.dry {
        if all {
            pr!("would stage everything (git add -A)");
        }
    } else if all {
        run(&["add", "-A"]);
    } else if tracked {
        run(&["add", "-u"]);
    }
    if !g.dry && ok(&["diff", "--cached", "--quiet"]) && has_commits() {
        if changes() == 0 {
            pr!("gx: nothing to commit, the work tree is clean");
        } else {
            err("nothing is staged. Use gx save --all to stage everything, or git add FILE");
            return 1;
        }
        return 0;
    }
    let found = scan(g.max_mb);
    if !found.is_empty() {
        pr!("gx: found things worth a second look in the staged changes:");
        for (k, f, d) in &found {
            pr!("  {k:<7} {f}  ({d})");
        }
        if g.force {
            pr!("gx: --force given, committing anyway");
        } else {
            err("not committing. Fix or unstage them (git restore --staged FILE), or run again with --force");
            return 1;
        }
    }
    let b = branch();
    if is_protected(g, &b) && has_upstream() {
        pr!("gx: note: you are committing straight to {b} (gx new NAME starts a branch)");
    }
    if msg.is_empty() {
        if auto {
            let names = lines(&out_s(&["diff", "--cached", "--name-only"]));
            let first: Vec<&str> = names.iter().take(3).map(String::as_str).collect();
            msg = format!("Update {}", first.join(", "));
            if names.len() > 3 {
                msg = format!("{msg} and {} more", names.len() - 3);
            }
        } else {
            err("a message is needed: gx save \"message\"   (or --auto to describe the files)");
            return 1;
        }
    }
    if g.dry {
        pr!("would commit with message: {msg}");
        return 0;
    }
    if run(&["commit", "-q", "-m", &msg]) != 0 {
        return 1;
    }
    let sha = out_s(&["rev-parse", "--short", "HEAD"]);
    pr!("gx: committed {sha} on {b}: {msg}");
    event("gx:saved", &[&sha, &b]);
    if push {
        return cmd_push(g);
    }
    0
}

fn cmd_push(g: &Gx) -> i32 {
    if !need_repo() {
        return 1;
    }
    let b = branch();
    if b.is_empty() {
        err("detached HEAD: nothing to push");
        return 1;
    }
    let remotes = out_s(&["remote"]);
    if remotes.is_empty() {
        err("this repository has no remote (git remote add origin URL)");
        return 1;
    }
    if g.dry {
        pr!("would push {b}");
        return 0;
    }
    if has_upstream() {
        run(&["push"])
    } else {
        let r = remotes.lines().next().unwrap_or("origin");
        run(&["push", "-u", r, &b])
    }
}

fn cmd_new(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let Some(name) = a.first() else {
        err("usage: gx new BRANCH [FROM]");
        return 1;
    };
    if !ok(&["check-ref-format", "--branch", name]) {
        err(&format!("not a valid branch name: {name}"));
        return 1;
    }
    if g.dry {
        pr!("would create and switch to {name}");
        return 0;
    }
    match a.get(1) {
        Some(from) => run(&["switch", "-c", name, from]),
        None => run(&["switch", "-c", name]),
    }
}

fn cmd_switch(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let Some(t) = a.first() else {
        err("usage: gx switch BRANCH");
        return 1;
    };
    if g.dry {
        pr!("would switch to {t} (carrying uncommitted changes along, or stashing them)");
        return 0;
    }
    if base_cmd(&["switch", t])
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return 0;
    }
    if changes() == 0 {
        return run(&["switch", t]);
    }
    run(&[
        "stash",
        "push",
        "-q",
        "-u",
        "-m",
        &format!("gx: carried to {t}"),
    ]);
    if run(&["switch", t]) == 0 {
        if run(&["stash", "pop", "-q"]) == 0 {
            pr!("gx: switched to {t} with your changes");
        } else {
            pr!("gx: switched to {t}; the changes conflict, they are kept in the stash (gx stash list)");
        }
        0
    } else {
        run(&["stash", "pop", "-q"]);
        1
    }
}

fn cmd_stash(a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let first = a.first().map(String::as_str).unwrap_or("");
    let second = a.get(1).cloned().unwrap_or_else(|| "0".into());
    match first {
        "list" => run(&["stash", "list", "--format=%gd  %cr  %s"]),
        "pop" => run(&["stash", "pop"]),
        "show" => run(&["stash", "show", "-p", &format!("stash@{{{second}}}")]),
        "drop" => {
            let sha = out_s(&[
                "rev-parse",
                "-q",
                "--verify",
                &format!("stash@{{{second}}}"),
            ]);
            if sha.is_empty() {
                err(&format!("no such stash: {second}"));
                return 1;
            }
            run(&["update-ref", &format!("refs/ish/stash/{sha}"), &sha]);
            let c = run(&["stash", "drop", &format!("stash@{{{second}}}")]);
            pr!("gx: dropped; recover with: git stash apply {sha}");
            c
        }
        "" => run(&["stash", "push", "-u"]),
        m => run(&["stash", "push", "-u", "-m", m]),
    }
}

fn cmd_ignore(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    if a.is_empty() {
        err("usage: gx ignore PATTERN...");
        return 1;
    }
    let top = PathBuf::from(out_s(&["rev-parse", "--show-toplevel"]));
    let file = top.join(".gitignore");
    for p in a {
        if g.dry {
            pr!("would add {p} to .gitignore");
        } else {
            let present = fs::read_to_string(&file)
                .map(|t| t.lines().any(|l| l == p))
                .unwrap_or(false);
            if present {
                pr!("gx: {p} is already in .gitignore");
            } else {
                if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&file) {
                    let _ = writeln!(f, "{p}");
                }
                pr!("gx: added {p} to .gitignore");
            }
        }
        if !g.dry && !out_s(&["ls-files", "--", p]).is_empty() {
            run(&["rm", "-r", "-q", "--cached", "--", p]);
            pr!("gx: stopped tracking {p} (the files stay on disk; commit to finish)");
        }
    }
    0
}

// --------------------------------------------------------------------- sync --

fn stash_note(stashed: bool) -> &'static str {
    if stashed {
        ". Your uncommitted changes wait in the stash (gx stash pop afterwards)"
    } else {
        ""
    }
}

fn cmd_sync(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let (mut mode, mut auto, mut push) = ("ff", false, false);
    for x in a {
        match x.as_str() {
            "--rebase" => mode = "rebase",
            "--merge" => mode = "merge",
            "--autostash" => auto = true,
            "--push" => push = true,
            o => {
                err(&format!("unknown option: {o}"));
                return 1;
            }
        }
    }
    if out_s(&["remote"]).is_empty() {
        err("this repository has no remote, nothing to sync with");
        return 1;
    }
    let op = operation();
    if !op.is_empty() {
        err(&format!(
            "a {op} is in progress; finish it first (gx conflicts)"
        ));
        return 1;
    }
    let b = branch();
    if b.is_empty() {
        err("detached HEAD; switch to a branch first (gx switch BRANCH)");
        return 1;
    }
    if g.dry {
        pr!("would fetch all remotes (pruning deleted branches), then update {b} ({mode})");
        return 0;
    }
    if run(&["fetch", "--all", "--prune", "--quiet"]) != 0 {
        err("fetch failed (no network, or the remote refused); nothing was changed");
        return 1;
    }
    if !has_upstream() {
        pr!("gx: fetched. {b} has no upstream; publish it with: gx push");
        event("gx:synced", &[&b]);
        return 0;
    }
    let ahead = out_s(&["rev-list", "--count", "@{u}..HEAD"]);
    let behind = out_s(&["rev-list", "--count", "HEAD..@{u}"]);
    if behind == "0" {
        pr!(
            "gx: {b} is up to date with {}",
            out_s(&["rev-parse", "--abbrev-ref", "@{u}"])
        );
    } else {
        let mut stashed = false;
        if changes() != 0 {
            if auto {
                run(&[
                    "stash",
                    "push",
                    "-q",
                    "-u",
                    "-m",
                    "gx: autostash before sync",
                ]);
                stashed = true;
            } else {
                err("you have uncommitted changes; commit them (gx save), or use gx sync --autostash");
                return 1;
            }
        }
        let id = backup(g, "sync");
        if ahead == "0" {
            run(&["merge", "--ff-only", "-q", "@{u}"]);
            pr!("gx: fast-forwarded {b} by {behind} commit(s)");
        } else if mode == "rebase" {
            if run_quiet(&["rebase", "@{u}"]) == 0 {
                pr!("gx: rebased your {ahead} commit(s) onto {behind} new one(s)");
            } else {
                err(&format!("the rebase hit conflicts. Run gx conflicts to see them. Give up with gx conflicts abort (backup: {id}){}", stash_note(stashed)));
                return 1;
            }
        } else if mode == "merge" {
            if run_quiet(&["merge", "--no-edit", "-q", "@{u}"]) == 0 {
                pr!("gx: merged {behind} new commit(s)");
            } else {
                err(&format!("the merge hit conflicts. Run gx conflicts to see them. Give up with gx conflicts abort (backup: {id}){}", stash_note(stashed)));
                return 1;
            }
        } else {
            err(&format!("{b} has diverged: {ahead} local and {behind} remote commit(s). Choose: gx sync --rebase or gx sync --merge"));
            if stashed {
                run(&["stash", "pop", "-q"]);
            }
            return 1;
        }
        if stashed {
            if run(&["stash", "pop", "-q"]) == 0 {
                pr!("gx: your uncommitted changes are back");
            } else {
                pr!("gx: your uncommitted changes conflict with the update; they are in the stash (gx stash list), resolve with gx conflicts");
            }
        }
    }
    event("gx:synced", &[&b]);
    if push && out_s(&["rev-list", "--count", "@{u}..HEAD"]) != "0" {
        return cmd_push(g);
    }
    0
}

// ---------------------------------------------------------------- conflicts --

fn markers(f: &str) -> usize {
    fs::read_to_string(f)
        .map(|t| t.lines().filter(|l| l.starts_with("<<<<<<< ")).count())
        .unwrap_or(0)
}

fn cmd_conflicts(a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let op = operation();
    let sub = a.first().map(String::as_str).unwrap_or("");
    if sub == "abort" {
        if op.is_empty() {
            pr!("gx: nothing in progress");
            return 0;
        }
        match op.as_str() {
            "merge" => run(&["merge", "--abort"]),
            "rebase" => run(&["rebase", "--abort"]),
            "cherry-pick" => run(&["cherry-pick", "--abort"]),
            "revert" => run(&["revert", "--abort"]),
            _ => run(&["bisect", "reset"]),
        };
        pr!("gx: {op} aborted, your branch is as it was");
        return 0;
    }
    if sub == "take" {
        let side = a.get(1).map(String::as_str).unwrap_or("");
        let f = a.get(2).map(String::as_str).unwrap_or("");
        if (side != "ours" && side != "theirs") || f.is_empty() {
            err("usage: gx conflicts take ours|theirs FILE");
            return 1;
        }
        // during a rebase git swaps the sides; keep the words meaning "my work" / "their work"
        let real = if op == "rebase" {
            if side == "ours" {
                "theirs"
            } else {
                "ours"
            }
        } else {
            side
        };
        if run(&["checkout", &format!("--{real}"), "--", f]) == 0 {
            run(&["add", "--", f]);
        }
        pr!("gx: took {side} for {f}");
        return 0;
    }
    if sub == "continue" {
        if op.is_empty() {
            err("nothing to continue");
            return 1;
        }
        let left = out_s(&["diff", "--name-only", "--diff-filter=U"]);
        if !left.is_empty() {
            err(&format!("still conflicted: {left}"));
            return 1;
        }
        for f in lines(&out_s(&["diff", "--cached", "--name-only"])) {
            if fs::read_to_string(&f)
                .map(|t| t.lines().any(|l| l.starts_with("<<<<<<< ")))
                .unwrap_or(false)
            {
                err(&format!(
                    "{f} still has conflict markers (<<<<<<<); edit it, then git add {f}"
                ));
                return 1;
            }
        }
        let verb = match op.as_str() {
            "merge" | "rebase" | "cherry-pick" | "revert" => op.clone(),
            _ => return 0,
        };
        return base_cmd(&[&verb, "--continue"])
            .env("GIT_EDITOR", "true")
            .status()
            .map(|s| s.code().unwrap_or(1))
            .unwrap_or(1);
    }
    let files = lines(&out_s(&["diff", "--name-only", "--diff-filter=U"]));
    if files.is_empty() {
        if !op.is_empty() {
            pr!("gx: no conflicts left, but a {op} is in progress. Finish it: gx conflicts continue");
        } else {
            pr!("gx: no conflicts");
        }
        return 0;
    }
    pr!("gx: {} conflicted file(s) during {op}:", files.len());
    for f in &files {
        pr!("  {f}   ({} conflict block(s))", markers(f));
    }
    pr!("");
    pr!("For each file, either edit it (remove the <<<<<<< ======= >>>>>>> lines) and run git add FILE,");
    pr!("or pick a side:   gx conflicts take ours FILE    (the branch you are on)");
    pr!("                  gx conflicts take theirs FILE  (the incoming changes)");
    pr!("Then:             gx conflicts continue          (or gx conflicts abort to go back)");
    0
}

// ----------------------------------------------------------------- branches --

fn cmd_branches() -> i32 {
    if !need_repo() {
        return 1;
    }
    let base = base();
    let cur = out_s(&["symbolic-ref", "--short", "-q", "HEAD"]);
    let merged: Vec<String> = lines(&out_s(&[
        "branch",
        "--format=%(refname:short)",
        "--merged",
        &base,
    ]));
    pr!(
        "{:<2} {:<28} {:<24} {:<14} {:<8} {}",
        "",
        "BRANCH",
        "UPSTREAM",
        "STATE",
        "MERGED",
        "LAST COMMIT"
    );
    let rows = out_s(&[
        "for-each-ref", "--sort=-committerdate",
        "--format=%(refname:short)|%(upstream:short)|%(upstream:track,nobracket)|%(committerdate:relative)|%(subject)",
        "refs/heads",
    ]);
    for l in rows.lines() {
        let mut f = l.splitn(5, '|');
        let (name, up, track, date, subj) = (
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
            f.next().unwrap_or(""),
        );
        let mark = if name == cur { "*" } else { " " };
        let upv = if up.is_empty() { "-" } else { up };
        let st = if track.is_empty() {
            if up.is_empty() {
                "local"
            } else {
                "in sync"
            }
        } else {
            track
        };
        let mg = if name == base {
            "base"
        } else if merged.iter().any(|m| m == name) {
            "yes"
        } else {
            "no"
        };
        let subj50: String = subj.chars().take(50).collect();
        pr!("{mark:<2} {name:<28} {upv:<24} {st:<14} {mg:<8} {subj50} ({date})");
    }
    0
}

// ------------------------------------------------------------------ cleanup --

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk_files(&p, out),
            Ok(t) if t.is_file() => out.push(p),
            _ => {}
        }
    }
}

/// Lock files in the git dir untouched for 10 minutes: leftovers of a crash.
fn stale_locks() -> Vec<String> {
    let gd = gitdir();
    if gd.is_empty() {
        return vec![];
    }
    let mut files = vec![];
    walk_files(Path::new(&gd), &mut files);
    let mut v: Vec<String> = files
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "lock"))
        .filter(|p| {
            fs::metadata(p)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d > Duration::from_secs(600))
        })
        .map(|p| p.display().to_string())
        .collect();
    v.sort();
    v
}

/// Stash refs older than `days`: (ref, age in days), highest index first.
fn old_stashes(days: u64) -> Vec<(String, i64)> {
    let now = now_secs();
    let mut v: Vec<(String, i64)> = out_s(&["stash", "list", "--format=%gd|%ct"])
        .lines()
        .filter_map(|l| {
            let (r, ts) = l.split_once('|')?;
            let age = (now - ts.trim().parse::<i64>().ok()?) / 86400;
            (age >= days as i64).then(|| (r.to_string(), age))
        })
        .collect();
    let idx = |r: &str| {
        r.split_once('{')
            .and_then(|(_, n)| n.trim_end_matches('}').parse::<i64>().ok())
            .unwrap_or(0)
    };
    v.sort_by_key(|(r, _)| std::cmp::Reverse(idx(r)));
    v
}

fn cmd_cleanup(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let gc = a.iter().any(|x| x == "--gc");
    let apply = g.yes;
    let base = base();
    let cur = branch();
    let mut total = 0usize;

    let skip = |b: &str| {
        b == base
            || (!cur.is_empty() && b == cur)
            || ["develop", "main", "master", "trunk"].contains(&b)
    };
    let merged: Vec<String> = lines(&out_s(&[
        "branch",
        "--format=%(refname:short)",
        "--merged",
        &base,
    ]))
    .into_iter()
    .filter(|b| !skip(b))
    .collect();
    let gone: Vec<String> = out_s(&[
        "for-each-ref",
        "--format=%(refname:short) %(upstream:track)",
        "refs/heads",
    ])
    .lines()
    .filter_map(|l| l.strip_suffix(" [gone]").map(str::to_string))
    .filter(|b| cur.is_empty() || *b != cur)
    .collect();
    let both: BTreeSet<String> = merged.iter().chain(gone.iter()).cloned().collect();
    for b in &both {
        let why = if gone.contains(b) {
            "its remote branch is gone".to_string()
        } else {
            format!("merged into {base}")
        };
        if apply {
            let sha = out_s(&["rev-parse", &format!("refs/heads/{b}")]);
            run(&["update-ref", &format!("refs/ish/deleted/{b}"), &sha]);
            run_quiet(&["branch", "-D", b]);
            pr!("removed branch {b} ({why}; get it back: gx recover refs/ish/deleted/{b} {b})");
        } else {
            pr!("would remove branch {b} ({why})");
        }
        total += 1;
    }

    for (r, age) in old_stashes(g.stash_days) {
        if apply {
            let sha = out_s(&["rev-parse", &r]);
            run(&["update-ref", &format!("refs/ish/stash/{sha}"), &sha]);
            run_quiet(&["stash", "drop", "-q", &r]);
            pr!("dropped {r} ({age} days old; get it back: git stash apply {sha})");
        } else {
            pr!("would drop {r} ({age} days old)");
        }
        total += 1;
    }

    for f in stale_locks() {
        if apply {
            let _ = fs::remove_file(&f);
            pr!("removed stale lock {f}");
        } else {
            pr!("would remove stale lock {f}");
        }
        total += 1;
    }

    for r in lines(&out_s(&["remote"])) {
        let pr_n = out_s(&["remote", "prune", &r, "--dry-run"])
            .lines()
            .filter(|l| l.contains("would prune"))
            .count();
        if pr_n != 0 {
            if apply {
                run_quiet(&["remote", "prune", &r]);
                pr!("pruned {pr_n} stale remote branch(es) of {r}");
            } else {
                pr!("would prune {pr_n} stale remote branch(es) of {r}");
            }
            total += pr_n;
        }
    }

    if gc {
        if apply {
            run(&["gc", "--quiet"]);
            pr!("ran git gc");
        } else {
            pr!("would run git gc");
        }
    }

    if total == 0 && !gc {
        pr!("gx: nothing to clean up");
    } else if apply {
        pr!("gx: cleaned up {total} item(s)");
        event("gx:cleaned", &[&total.to_string()]);
    } else {
        pr!("gx: nothing was changed. Run gx cleanup --yes to do it.");
    }
    0
}

// ------------------------------------------------------------------- health --

fn dir_kb(dir: &Path) -> u64 {
    let mut files = vec![];
    walk_files(dir, &mut files);
    files
        .iter()
        .filter_map(|f| fs::metadata(f).ok())
        .map(|m| m.len().div_ceil(1024))
        .sum()
}

fn large_tracked(mb: u64) -> Vec<String> {
    let o = base_cmd(&["ls-files", "-z"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok();
    let Some(o) = o else { return vec![] };
    String::from_utf8_lossy(&o.stdout)
        .split('\0')
        .filter(|f| !f.is_empty())
        .filter_map(|f| {
            let m = fs::metadata(f).ok().filter(|m| m.is_file())?;
            (m.len() > mb * 1024 * 1024).then(|| format!("{} MB  {f}", m.len() / 1024 / 1024))
        })
        .collect()
}

fn cmd_health(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let (mut fails, mut warns) = (0, 0);
    let top = out_s(&["rev-parse", "--show-toplevel"]);
    pr!("health of {top}");

    let (name, email) = (
        out_s(&["config", "user.name"]),
        out_s(&["config", "user.email"]),
    );
    if name.is_empty() || email.is_empty() {
        pr!("  WARN  identity: user.name or user.email is not set (commits will fail)");
        warns += 1;
    } else {
        pr!("  OK    identity: {name} <{email}>");
    }

    if ok(&["fsck", "--connectivity-only"]) {
        pr!("  OK    integrity: object database is connected");
    } else {
        pr!("  FAIL  integrity: git fsck found problems (run: git fsck)");
        fails += 1;
    }

    let mb = dir_kb(Path::new(&gitdir())) / 1024;
    if mb > g.big_repo_mb {
        pr!("  WARN  size: .git is {mb} MB (gx cleanup --gc may help; large files: gx health shows them)");
        warns += 1;
    } else {
        pr!("  OK    size: .git is {mb} MB");
    }

    let loose: u64 = out_s(&["count-objects"])
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    if loose > 6000 {
        pr!("  WARN  loose objects: {loose} (run gx cleanup --gc)");
        warns += 1;
    }

    let big = large_tracked(g.max_mb);
    if !big.is_empty() {
        pr!("  WARN  large files tracked (over {} MB):", g.max_mb);
        for l in big.iter().take(5) {
            pr!("          {l}");
        }
        warns += 1;
    }

    let locks = stale_locks();
    if !locks.is_empty() {
        pr!(
            "  WARN  stale lock files: {} (gx cleanup --yes removes them)",
            locks.len()
        );
        warns += 1;
    }

    let op = operation();
    if !op.is_empty() {
        pr!("  WARN  a {op} is in progress (gx conflicts)");
        warns += 1;
    }

    let b = branch();
    if b.is_empty() {
        pr!("  WARN  HEAD is detached; commits made now can get lost (gx new NAME keeps them)");
        warns += 1;
    } else {
        pr!("  OK    branch: {b}");
    }

    let ch = changes();
    if ch != 0 {
        pr!("  WARN  {ch} uncommitted change(s) (gx save)");
        warns += 1;
    } else {
        pr!("  OK    work tree is clean");
    }

    if !b.is_empty() {
        if has_upstream() {
            let ahead = out_s(&["rev-list", "--count", "@{u}..HEAD"]);
            let behind = out_s(&["rev-list", "--count", "HEAD..@{u}"]);
            let upn = out_s(&["rev-parse", "--abbrev-ref", "@{u}"]);
            if ahead != "0" {
                pr!("  WARN  {ahead} commit(s) not pushed (gx push)");
                warns += 1;
            }
            if behind != "0" {
                pr!("  WARN  {behind} commit(s) behind {upn} (gx sync)");
                warns += 1;
            }
            if ahead == "0" && behind == "0" {
                pr!("  OK    in sync with {upn}");
            }
        } else if !out_s(&["remote"]).is_empty() {
            pr!("  WARN  {b} is not published (gx push)");
            warns += 1;
        } else {
            pr!("  OK    local-only repository (no remote)");
        }
    }

    let st = count_lines(&out_s(&["stash", "list"]));
    if st != 0 {
        let old = old_stashes(g.stash_days);
        if !old.is_empty() {
            pr!(
                "  WARN  {st} stash(es), {} older than {} days (gx cleanup)",
                old.len(),
                g.stash_days
            );
            warns += 1;
        } else {
            pr!("  OK    {st} stash(es)");
        }
    }

    let base = base();
    if !b.is_empty()
        && ok(&[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{base}"),
        ])
    {
        let m = lines(&out_s(&[
            "branch",
            "--format=%(refname:short)",
            "--merged",
            &base,
        ]))
        .into_iter()
        .filter(|x| *x != base && *x != b)
        .count();
        if m != 0 {
            pr!("  WARN  {m} branch(es) already merged into {base} (gx cleanup)");
            warns += 1;
        }
    }

    if !Path::new(&top).join(".gitignore").is_file() {
        pr!("  WARN  no .gitignore");
        warns += 1;
    }

    pr!("");
    pr!("{fails} problem(s), {warns} warning(s)");
    if fails != 0 {
        return 1;
    }
    if a.first().map(String::as_str) == Some("--strict") && warns != 0 {
        return 1;
    }
    0
}

// ----------------------------------------------------------- tags, releases --

fn last_tag() -> String {
    out(&["describe", "--tags", "--abbrev=0", "--match", "v[0-9]*"])
        .or_else(|| out(&["describe", "--tags", "--abbrev=0", "--match", "[0-9]*"]))
        .unwrap_or_default()
}

fn cmd_tags() -> i32 {
    if !need_repo() {
        return 1;
    }
    let t = out_s(&[
        "tag",
        "--sort=-v:refname",
        "--format=%(refname:short)  %(creatordate:short)  %(subject)",
    ]);
    for l in t.lines().take(20) {
        pr!("{l}");
    }
    0
}

fn changelog_text(from: &str) -> String {
    if from.is_empty() {
        out_s(&["log", "--no-merges", "--format=- %s (%h)"])
    } else {
        out_s(&[
            "log",
            &format!("{from}..HEAD"),
            "--no-merges",
            "--format=- %s (%h)",
        ])
    }
}

fn cmd_changelog(a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let from = a.first().cloned().unwrap_or_else(last_tag);
    let t = changelog_text(&from);
    if !t.is_empty() {
        pr!("{t}");
    }
    0
}

fn next_version(kind: &str, last: &str) -> String {
    let (mut pre, mut last) = (String::new(), last.to_string());
    if let Some(r) = last.strip_prefix('v') {
        pre = "v".into();
        last = r.to_string();
    }
    if last.is_empty() {
        last = "0.0.0".into();
        pre = "v".into();
    }
    let mut p = last
        .split('.')
        .map(|x| x.trim().parse::<u64>().unwrap_or(0));
    let (mut maj, mut min, mut pat) = (
        p.next().unwrap_or(0),
        p.next().unwrap_or(0),
        p.next().unwrap_or(0),
    );
    match kind {
        "major" => {
            maj += 1;
            min = 0;
            pat = 0;
        }
        "minor" => {
            min += 1;
            pat = 0;
        }
        _ => pat += 1,
    }
    format!("{pre}{maj}.{min}.{pat}")
}

fn is_semver(s: &str) -> bool {
    let s = s.strip_prefix('v').unwrap_or(s);
    let p: Vec<&str> = s.split('.').collect();
    p.len() == 3
        && p.iter()
            .all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()))
}

fn cmd_release(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let (mut kind, mut push, mut want, mut note) =
        ("patch".to_string(), false, false, String::new());
    for x in a {
        if want {
            note = x.clone();
            want = false;
        } else if x == "-m" {
            want = true;
        } else if x == "--push" {
            push = true;
        } else {
            kind = x.clone();
        }
    }
    if !has_commits() {
        err("no commits to release");
        return 1;
    }
    if changes() != 0 && !g.force {
        err("uncommitted changes: commit them first (gx save), or use --force");
        return 1;
    }
    let b = branch();
    let base = base();
    if b != base && !g.force {
        err(&format!(
            "releases are cut from {base}, you are on {} (use --force to override)",
            if b.is_empty() { "a detached HEAD" } else { &b }
        ));
        return 1;
    }
    let last = last_tag();
    let tag = if ["patch", "minor", "major"].contains(&kind.as_str()) {
        next_version(&kind, &last)
    } else if is_semver(&kind) {
        kind.clone()
    } else {
        err("usage: gx release [patch|minor|major|X.Y.Z] [-m MESSAGE] [--push]");
        return 1;
    };
    if ok(&["rev-parse", "-q", "--verify", &format!("refs/tags/{tag}")]) {
        err(&format!("tag {tag} already exists"));
        return 1;
    }
    let log = changelog_text(&last);
    if log.is_empty() {
        err(&format!(
            "no new commits since {}; nothing to release",
            if last.is_empty() { "the start" } else { &last }
        ));
        return 1;
    }
    if note.is_empty() {
        note = format!("Release {tag}");
    }
    let last_show = if last.is_empty() {
        "none".to_string()
    } else {
        last.clone()
    };
    if g.dry {
        pr!("would create tag {tag} (last: {last_show}) with:");
        for l in log.lines().take(20) {
            pr!("    {l}");
        }
        return 0;
    }
    run(&["tag", "-a", &tag, "-m", &format!("{note}\n\n{log}")]);
    pr!(
        "gx: created {tag} (previous: {last_show}), {} change(s)",
        count_lines(&log)
    );
    event("gx:released", &[&tag]);
    if push {
        match out_s(&["remote"]).lines().next() {
            Some(r) => {
                run(&["push", r, &tag]);
            }
            None => err("no remote to push the tag to"),
        }
    } else {
        pr!("gx: publish it with: git push origin {tag}   (or gx release --push next time)");
    }
    0
}

// ---------------------------------------------------------------- worktrees --

fn cmd_wt(g: &Gx, a: &[String]) -> i32 {
    if !need_repo() {
        return 1;
    }
    let sub = a.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" | "ls" => run(&["worktree", "list"]),
        "add" => {
            let Some(br) = a.get(1) else {
                err("usage: gx wt add BRANCH [PATH]");
                return 1;
            };
            let path = a.get(2).cloned().unwrap_or_else(|| {
                format!(
                    "{}-{}",
                    out_s(&["rev-parse", "--show-toplevel"]),
                    br.replace('/', "-")
                )
            });
            if g.dry {
                pr!("would add worktree {path} for {br}");
                return 0;
            }
            if ok(&[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{br}"),
            ]) {
                run(&["worktree", "add", &path, br])
            } else {
                run(&["worktree", "add", "-b", br, &path])
            }
        }
        "rm" | "remove" => {
            let Some(p) = a.get(1) else {
                err("usage: gx wt rm PATH");
                return 1;
            };
            if g.dry {
                pr!("would remove worktree {p}");
                return 0;
            }
            if g.force {
                run(&["worktree", "remove", "--force", p])
            } else {
                run(&["worktree", "remove", p])
            }
        }
        "prune" => run(&["worktree", "prune", "-v"]),
        _ => {
            err("usage: gx wt list|add BRANCH [PATH]|rm PATH|prune");
            1
        }
    }
}

// ---------------------------------------------------------------- many repos --

/// Repository paths under `dir` (like `find DIR -maxdepth 3 -name .git -prune`), sorted.
fn repo_paths(dir: &str) -> Vec<String> {
    fn rec(path: &str, depth: u32, found: &mut Vec<String>) {
        if depth > 3 {
            return;
        }
        let Ok(rd) = fs::read_dir(path) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let p = format!("{path}/{name}");
            if name == ".git" {
                found.push(p);
            } else if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                rec(&p, depth + 1, found);
            }
        }
    }
    let mut gits = vec![];
    rec(dir, 1, &mut gits);
    gits.sort();
    gits.into_iter()
        .map(|g| g.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or(g))
        .collect()
}

fn git_c(r: &str, args: &[&str]) -> String {
    let mut v = vec!["-C", r];
    v.extend_from_slice(args);
    out_s(&v)
}

fn cmd_repos(a: &[String]) -> i32 {
    let (mut d, mut fetch) = (".".to_string(), false);
    for x in a {
        if x == "--fetch" {
            fetch = true;
        } else {
            d = x.clone();
        }
    }
    pr!(
        "{:<34} {:<18} {:<8} {:<9} {}",
        "REPO",
        "BRANCH",
        "CHANGES",
        "SYNC",
        "STASH"
    );
    for r in repo_paths(&d) {
        if fetch {
            run_quiet(&["-C", &r, "fetch", "--quiet", "--all", "--prune"]);
        }
        let mut br = git_c(&r, &["symbolic-ref", "--short", "-q", "HEAD"]);
        if br.is_empty() {
            br = "(detached)".into();
        }
        let ch = count_lines(&git_c(&r, &["status", "--porcelain"]));
        let st = count_lines(&git_c(&r, &["stash", "list"]));
        let mut sync = "-".to_string();
        if ok(&["-C", &r, "rev-parse", "-q", "--verify", "@{u}"]) {
            let lr = git_c(&r, &["rev-list", "--left-right", "--count", "@{u}...HEAD"]);
            let mut it = lr.split_whitespace();
            let (behind, ahead) = (it.next().unwrap_or("0"), it.next().unwrap_or("0"));
            sync = if ahead == "0" && behind == "0" {
                "ok".into()
            } else {
                format!("+{ahead}/-{behind}")
            };
        }
        let name = r.strip_prefix(&format!("{d}/")).unwrap_or(&r);
        pr!("{name:<34} {br:<18} {ch:<8} {sync:<9} {st}");
    }
    0
}

fn cmd_all(g: &Gx, a: &[String]) -> i32 {
    let what = a.first().cloned().unwrap_or_default();
    let d = a.get(1).cloned().unwrap_or_else(|| ".".into());
    if what.is_empty() {
        err("usage: gx all sync|fetch|status|health [DIR]");
        return 1;
    }
    let paths = repo_paths(&d);
    if paths.is_empty() {
        pr!("gx: no repositories under {d}");
        return 0;
    }
    let mut bad = 0;
    let start = std::env::current_dir().unwrap_or_default();
    for r in &paths {
        pr!("== {r}");
        if what == "fetch" {
            if g.dry {
                pr!("would fetch");
            } else {
                run_quiet(&["-C", r, "fetch", "--all", "--prune", "--quiet"]);
            }
        } else {
            let _ = std::env::set_current_dir(r);
            let code = match what.as_str() {
                "sync" => cmd_sync(g, &[]),
                "status" => cmd_status(&[]),
                "health" => cmd_health(g, &[]),
                _ => {
                    err(&format!("unknown: {what} (sync|fetch|status|health)"));
                    let _ = std::env::set_current_dir(&start);
                    return 1;
                }
            };
            if code != 0 {
                bad += 1;
            }
            let _ = std::env::set_current_dir(&start);
        }
    }
    pr!("gx: {} repositories, {bad} with problems", paths.len());
    if bad != 0 {
        1
    } else {
        0
    }
}

// ------------------------------------------------------------- info, prompt --

fn info() {
    if ok(&["rev-parse", "--is-inside-work-tree"]) {
        pr!("repo={}", out_s(&["rev-parse", "--show-toplevel"]));
        pr!("branch={}", branch());
        pr!("changes={}", changes());
        pr!("stashes={}", count_lines(&out_s(&["stash", "list"])));
        pr!("last_commit={}", out_s(&["log", "-1", "--format=%h %s"]));
    }
}

/// The prompt hook publishes " (branch*)" in PROMPT_EXTRA.
fn prompt_hook() {
    if ok(&["rev-parse", "--is-inside-work-tree"]) {
        let mut b = branch();
        if b.is_empty() {
            b = out_s(&["rev-parse", "--short", "HEAD"]);
        }
        let mark = if changes() != 0 { "*" } else { "" };
        shell_script(&format!(
            "export PROMPT_EXTRA={}",
            sq(&format!(" ({b}{mark})"))
        ));
    } else {
        shell_script("export PROMPT_EXTRA=''");
    }
}

fn hook_command() -> String {
    let bin = std::env::var("ISH_MODULE_BIN").unwrap_or_else(|_| {
        std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    });
    format!("{} --ish-hook prompt", sq(&bin))
}

fn cmd_prompt(a: &[String]) -> i32 {
    match a.first().map(String::as_str) {
        Some("on") => {
            shell_script(&format!("hook add prompt {}", sq(&hook_command())));
            pr!("gx: the prompt now shows the branch (turn off: gx prompt off)");
            0
        }
        Some("off") => {
            shell_script(&format!("hook rm prompt {}", sq(&hook_command())));
            shell_script("export PROMPT_EXTRA=''");
            pr!("gx: prompt segment removed");
            0
        }
        _ => {
            err("usage: gx prompt on|off");
            1
        }
    }
}

// --------------------------------------------------------------------- help --

fn cmd_help() -> i32 {
    for l in [
        "gx: look after local git repositories from ish (module git)",
        "",
        "Daily",
        "  gx status [--json]            branch, upstream, changes, stashes, what to do next",
        "  gx save [MSG] [-a|-u] [--auto] [--push]   check staged files for secrets/huge files/conflict markers, then commit",
        "  gx sync [--rebase|--merge] [--autostash] [--push]   fetch, prune, update the branch safely",
        "  gx push                       push the branch (sets the upstream the first time)",
        "  gx new BRANCH [FROM]          gx switch BRANCH    (switch keeps uncommitted work)",
        "  gx stash [MSG] | list | pop | show [N] | drop [N]",
        "  gx log [N]                    gx amend [MSG]      gx ignore PATTERN...",
        "",
        "Undo and recovery (a backup is taken before anything destructive)",
        "  gx undo [N]                   take back the last N commits, keeping the changes staged",
        "  gx undo reflog | to REF       see where HEAD has been; go back to a point",
        "  gx discard FILE...            throw away uncommitted changes in files",
        "  gx backups | gx restore ID|latest   list backups; put commits and uncommitted work back",
        "  gx lost | gx recover SHA [BRANCH]   find unreachable commits; turn one into a branch",
        "",
        "Conflicts",
        "  gx conflicts                  list conflicted files and what to do",
        "  gx conflicts take ours|theirs FILE | continue | abort",
        "",
        "Maintenance",
        "  gx health [--strict]          integrity, size, large files, locks, unpushed/behind, stashes, merged branches",
        "  gx branches                   branches with upstream, state, merged flag, age",
        "  gx cleanup [--yes] [--gc]     merged/gone branches, old stashes, stale locks, stale remote branches",
        "",
        "Releases and more",
        "  gx release [patch|minor|major|X.Y.Z] [-m MSG] [--push]   tag with a changelog",
        "  gx tags | gx changelog [FROM]",
        "  gx wt list | add BRANCH [PATH] | rm PATH | prune         worktrees",
        "  gx repos [DIR] [--fetch]      gx all sync|fetch|status|health [DIR]    many repositories",
        "  gx prompt on|off              show the branch in the prompt        info git   the same facts as a table",
        "",
        "Options on any change: --dry-run (show only), --force (override a refusal), --yes (confirm).",
        "Settings: GX_MAX_MB GX_BASE GX_PROTECTED GX_STASH_DAYS GX_KEEP_BACKUPS GX_BIG_REPO_MB.",
        "Events: gx:saved gx:synced gx:cleaned gx:released gx:backup gx:restored (hook add EVENT CMD).",
    ] {
        pr!("{l}");
    }
    0
}

// ----------------------------------------------------------------- dispatch --

fn dispatch(args: &[String]) -> i32 {
    let mut g = Gx::new();
    let c = args
        .first()
        .map(String::as_str)
        .filter(|c| !c.is_empty())
        .unwrap_or("help")
        .to_string();
    let mut r: Vec<String> = vec![];
    for a in args.iter().skip(1) {
        match a.as_str() {
            "--dry-run" | "-n" => g.dry = true,
            "--force" | "-f" => g.force = true,
            "--yes" | "-y" => g.yes = true,
            "" => {}
            _ => r.push(a.clone()),
        }
    }
    match c.as_str() {
        "help" | "--help" | "-h" => cmd_help(),
        "status" | "st" => cmd_status(&r),
        "save" | "commit" => cmd_save(&g, &r),
        "push" => cmd_push(&g),
        "sync" => cmd_sync(&g, &r),
        "new" => cmd_new(&g, &r),
        "switch" | "sw" => cmd_switch(&g, &r),
        "stash" => cmd_stash(&r),
        "log" => cmd_log(&r),
        "amend" => cmd_amend(&g, &r),
        "ignore" => cmd_ignore(&g, &r),
        "undo" => cmd_undo(&g, &r),
        "discard" => cmd_discard(&g, &r),
        "backups" => cmd_backups(),
        "restore" => cmd_restore(&g, &r),
        "lost" => cmd_lost(),
        "recover" => cmd_recover(&g, &r),
        "conflicts" => cmd_conflicts(&r),
        "health" => cmd_health(&g, &r),
        "branches" | "br" => cmd_branches(),
        "cleanup" => cmd_cleanup(&g, &r),
        "release" => cmd_release(&g, &r),
        "tags" => cmd_tags(),
        "changelog" => cmd_changelog(&r),
        "wt" | "worktree" => cmd_wt(&g, &r),
        "repos" => cmd_repos(&r),
        "all" => cmd_all(&g, &r),
        "prompt" => cmd_prompt(&r),
        _ => {
            err(&format!("unknown command: {c} (try: gx help)"));
            1
        }
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        Some("--ish-manifest") => {
            pr!("description: Maintain local git repositories: status, safe commits, sync, undo and recovery, cleanup, health, releases, worktrees, many repos");
            pr!("version: {}", env!("CARGO_PKG_VERSION"));
            pr!("command: gx");
            pr!("info: git");
            pr!("env: GX_");
            return;
        }
        Some("--ish-info") => {
            info();
            return;
        }
        Some("--ish-hook") => {
            if argv.get(1).map(String::as_str) == Some("prompt") {
                prompt_hook();
            }
            return;
        }
        _ => {}
    }
    // Invoked by the shell as `BIN gx ARGS...`.
    let code = dispatch(argv.get(1..).unwrap_or(&[]));
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}
