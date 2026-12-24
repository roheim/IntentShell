//! Tests for the bundled `git` module (`modules/git/main.rs`, command `gx`).
//! They drive the real `ish` binary and the real `git` against throwaway
//! repositories (a bare "remote" plus clones) in a temp directory. Skipped
//! when `git` is not installed.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn have_git() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

struct Rig {
    dir: PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("ish-git-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("gitconfig"),
            "[user]\n\tname = Test\n\temail = test@example.com\n[init]\n\tdefaultBranch = main\n[advice]\n\tdetachedHead = false\n",
        )
        .unwrap();
        let r = Rig { dir };
        r.git(&r.dir, &["init", "-q", "--bare", "remote.git"]);
        r.git(&r.dir, &["clone", "-q", "remote.git", "work"]);
        r.git(&r.dir, &["clone", "-q", "remote.git", "other"]);
        r
    }

    fn work(&self) -> PathBuf {
        self.dir.join("work")
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A first commit in `work`, pushed, with `other` caught up.
    fn seed(&self) {
        fs::write(self.work().join("a.txt"), "one\n").unwrap();
        self.git(&self.work(), &["add", "."]);
        self.git(&self.work(), &["commit", "-qm", "one"]);
        self.git(&self.work(), &["push", "-q", "-u", "origin", "main"]);
        self.git(&self.dir.join("other"), &["pull", "-q"]);
    }

    /// Run `script` inside `work` with the module loaded; returns (stdout+stderr, status).
    fn gx(&self, script: &str) -> (String, i32) {
        self.gx_in("work", script)
    }

    fn gx_in(&self, sub: &str, script: &str) -> (String, i32) {
        let module = env!("CARGO_BIN_EXE_ish-module-git");
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .arg("-c")
            .arg(format!("module load {module}\n{script}"))
            .current_dir(self.dir.join(sub))
            .env("INTENTSHELL_HOME", self.dir.join("home"))
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (text, out.status.code().unwrap_or(-1))
    }

    fn write(&self, rel: &str, body: &str) {
        fs::write(self.work().join(rel), body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.work().join(rel)).unwrap_or_default()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

macro_rules! need_git {
    () => {
        if !have_git() {
            eprintln!("git not installed, skipping");
            return;
        }
    };
}

#[test]
fn status_save_and_push() {
    need_git!();
    let r = Rig::new("save");
    r.write("a.txt", "hello\n");
    let (out, _) = r.gx("gx status");
    assert!(
        out.contains("1 untracked") && out.contains("gx save"),
        "{out}"
    );
    let (out, code) = r.gx("gx save \"first\" --all --push");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("committed") && out.contains("first"), "{out}");
    assert_eq!(r.git(&r.work(), &["log", "-1", "--format=%s"]), "first");
    assert_eq!(
        r.git(
            &r.dir.join("remote.git"),
            &["log", "-1", "--format=%s", "main"]
        ),
        "first"
    );
    let (out, _) = r.gx("gx save \"again\"");
    assert!(out.contains("clean"), "{out}");
    let (out, _) = r.gx("gx status --json");
    assert!(
        out.contains("\"branch\":\"main\"") && out.contains("\"ahead\":0"),
        "{out}"
    );
}

#[test]
fn save_blocks_secrets_large_files_and_markers_unless_forced() {
    need_git!();
    let r = Rig::new("scan");
    r.seed();
    r.write("cfg.txt", "api_key = \"abcd1234efgh5678\"\n");
    r.write("key.pem", "x\n");
    r.write("m.txt", "<<<<<<< HEAD\nx\n");
    let (out, code) = r.gx("gx save \"oops\" --all");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("hard-coded credential")
            && out.contains("credentials file")
            && out.contains("conflict marker"),
        "{out}"
    );
    assert_eq!(
        r.git(&r.work(), &["log", "-1", "--format=%s"]),
        "one",
        "nothing committed"
    );
    let (out, code) = r.gx("gx save \"ok\" --force");
    assert_eq!(code, 0, "{out}");
    assert_eq!(r.git(&r.work(), &["log", "-1", "--format=%s"]), "ok");
    // large file, with a 1 MB limit
    fs::write(r.work().join("big.bin"), vec![b'a'; 2 * 1024 * 1024]).unwrap();
    let (out, code) = r.gx("GX_MAX_MB=1\ngx save big -a");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("large") && out.contains("big.bin"), "{out}");
}

#[test]
fn dry_run_changes_nothing() {
    need_git!();
    let r = Rig::new("dry");
    r.seed();
    r.write("n.txt", "new\n");
    let (out, code) = r.gx("gx save \"nope\" --all --dry-run");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("would commit"), "{out}");
    assert_eq!(r.git(&r.work(), &["log", "-1", "--format=%s"]), "one");
    assert!(r
        .git(&r.work(), &["status", "--porcelain"])
        .contains("?? n.txt"));
}

#[test]
fn undo_and_restore_bring_work_back() {
    need_git!();
    let r = Rig::new("undo");
    r.seed();
    r.write("b.txt", "b\n");
    r.gx("gx save \"second\" -a");
    let (out, code) = r.gx("gx undo");
    assert_eq!(code, 0, "{out}");
    assert_eq!(r.git(&r.work(), &["log", "-1", "--format=%s"]), "one");
    assert!(
        r.git(&r.work(), &["status", "--porcelain"])
            .contains("A  b.txt"),
        "changes stay staged"
    );
    // discard takes a backup that restore can bring back
    r.write("a.txt", "changed\n");
    let (out, _) = r.gx("gx discard a.txt");
    assert!(out.contains("backup"), "{out}");
    assert_eq!(r.read("a.txt"), "one\n");
    let (out, code) = r.gx("gx restore latest");
    assert_eq!(code, 0, "{out}");
    assert_eq!(r.read("a.txt"), "changed\n", "{out}");
    let (out, _) = r.gx("gx backups");
    assert!(out.contains("discard") && out.contains("undo"), "{out}");
}

#[test]
fn discard_does_not_claim_to_discard_what_it_cannot() {
    need_git!();
    let r = Rig::new("discardnew");
    r.seed();
    r.write("new.txt", "mine\n");
    let (out, code) = r.gx("gx discard new.txt");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("not discarded") && !out.contains("gx: discarded"),
        "{out}"
    );
    assert_eq!(r.read("new.txt"), "mine\n");
}

#[test]
fn lost_commits_can_be_recovered() {
    need_git!();
    let r = Rig::new("lost");
    r.seed();
    r.write("b.txt", "b\n");
    r.gx("gx save \"keep me\" -a");
    let sha = r.git(&r.work(), &["rev-parse", "--short", "HEAD"]);
    r.git(&r.work(), &["reset", "-q", "--hard", "HEAD~1"]);
    r.git(&r.work(), &["reflog", "expire", "--expire=now", "--all"]);
    // the safety backup ref does not exist (reset was done outside gx), so it is lost
    let (out, _) = r.gx("gx lost");
    assert!(out.contains("keep me"), "{out}");
    let (out, code) = r.gx(&format!("gx recover {sha} saved"));
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        r.git(&r.work(), &["log", "-1", "--format=%s", "saved"]),
        "keep me"
    );
}

#[test]
fn sync_fast_forwards_and_reports_divergence() {
    need_git!();
    let r = Rig::new("sync");
    r.seed();
    let other = r.dir.join("other");
    fs::write(other.join("a.txt"), "remote\n").unwrap();
    r.git(&other, &["commit", "-qam", "remote change"]);
    r.git(&other, &["push", "-q"]);
    let (out, code) = r.gx("gx sync");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("fast-forwarded"), "{out}");
    assert_eq!(r.read("a.txt"), "remote\n");

    // diverge
    fs::write(other.join("o.txt"), "o\n").unwrap();
    r.git(&other, &["add", "."]);
    r.git(&other, &["commit", "-qm", "other"]);
    r.git(&other, &["push", "-q"]);
    r.write("l.txt", "l\n");
    r.gx("gx save local -a");
    let (out, code) = r.gx("gx sync");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("diverged") && out.contains("--rebase"),
        "{out}"
    );
    let (out, code) = r.gx("gx sync --rebase");
    assert_eq!(code, 0, "{out}");
    assert!(r.work().join("o.txt").exists() && r.work().join("l.txt").exists());
}

#[test]
fn sync_refuses_dirty_tree_unless_autostash() {
    need_git!();
    let r = Rig::new("auto");
    r.seed();
    let other = r.dir.join("other");
    fs::write(other.join("o.txt"), "o\n").unwrap();
    r.git(&other, &["add", "."]);
    r.git(&other, &["commit", "-qm", "other"]);
    r.git(&other, &["push", "-q"]);
    r.write("a.txt", "dirty\n");
    let (out, code) = r.gx("gx sync");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("--autostash"), "{out}");
    let (out, code) = r.gx("gx sync --autostash");
    assert_eq!(code, 0, "{out}");
    assert_eq!(r.read("a.txt"), "dirty\n");
    assert!(r.work().join("o.txt").exists());
}

#[test]
fn conflicts_are_listed_and_resolved() {
    need_git!();
    let r = Rig::new("conf");
    r.seed();
    let other = r.dir.join("other");
    fs::write(other.join("a.txt"), "theirs\n").unwrap();
    r.git(&other, &["commit", "-qam", "theirs"]);
    r.git(&other, &["push", "-q"]);
    r.write("a.txt", "mine\n");
    r.gx("gx save mine -a");
    let (out, code) = r.gx("gx sync --rebase");
    assert_eq!(code, 1, "{out}");
    let (out, _) = r.gx("gx conflicts");
    assert!(out.contains("a.txt") && out.contains("take ours"), "{out}");
    let (out, code) = r.gx("gx conflicts continue");
    assert_eq!(code, 1, "{out}");
    let (out, code) = r.gx("gx conflicts take ours a.txt\ngx conflicts continue");
    assert_eq!(code, 0, "{out}");
    assert!(
        r.git(&r.work(), &["status", "--porcelain=v1", "-b"])
            .contains("ahead 1"),
        "{out}"
    );
    assert_eq!(r.git(&r.work(), &["log", "-1", "--format=%s"]), "mine");
}

#[test]
fn conflicts_abort_returns_to_start() {
    need_git!();
    let r = Rig::new("abort");
    r.seed();
    let other = r.dir.join("other");
    fs::write(other.join("a.txt"), "theirs\n").unwrap();
    r.git(&other, &["commit", "-qam", "theirs"]);
    r.git(&other, &["push", "-q"]);
    r.write("a.txt", "mine\n");
    r.gx("gx save mine -a");
    r.gx("gx sync --merge");
    let (out, code) = r.gx("gx conflicts abort");
    assert_eq!(code, 0, "{out}");
    assert_eq!(r.read("a.txt"), "mine\n");
    assert_eq!(r.git(&r.work(), &["status", "--porcelain"]), "");
}

#[test]
fn cleanup_previews_then_removes_merged_branches_and_stale_locks() {
    need_git!();
    let r = Rig::new("clean");
    r.seed();
    r.gx("gx new feature/x");
    r.write("f.txt", "f\n");
    r.gx("gx save feat -a");
    r.gx("gx switch main");
    r.git(&r.work(), &["merge", "-q", "feature/x"]);
    let lock = r.work().join(".git/refs/heads/dead.lock");
    fs::write(&lock, "").unwrap();
    // `touch -d "2 hours ago"` is GNU only and silently fails on macOS
    let two_hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    fs::OpenOptions::new()
        .write(true)
        .open(&lock)
        .unwrap()
        .set_modified(two_hours_ago)
        .unwrap();
    let (out, code) = r.gx("gx cleanup");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("would remove branch feature/x") && out.contains("stale lock"),
        "{out}"
    );
    assert!(
        r.git(&r.work(), &["branch", "--list", "feature/x"])
            .contains("feature/x"),
        "preview only"
    );
    let (out, _) = r.gx("gx cleanup --yes");
    assert!(out.contains("removed branch feature/x"), "{out}");
    assert_eq!(r.git(&r.work(), &["branch", "--list", "feature/x"]), "");
    assert!(!lock.exists());
    // the branch can be brought back
    let (out, code) = r.gx("gx recover refs/ish/deleted/feature/x feature/x");
    assert_eq!(code, 0, "{out}");
    assert!(r
        .git(&r.work(), &["branch", "--list", "feature/x"])
        .contains("feature/x"));
}

#[test]
fn health_reports_problems() {
    need_git!();
    let r = Rig::new("health");
    r.seed();
    r.write("x.txt", "x\n");
    let (out, code) = r.gx("gx health");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("integrity") && out.contains("1 uncommitted"),
        "{out}"
    );
    let (_, code) = r.gx("gx health --strict");
    assert_eq!(code, 1, "warnings fail in strict mode");
}

#[test]
fn release_tags_with_changelog() {
    need_git!();
    let r = Rig::new("rel");
    r.seed();
    let (out, code) = r.gx("gx release minor");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("v0.1.0"), "{out}");
    r.write("b.txt", "b\n");
    r.gx("gx save \"add b\" -a");
    let (out, _) = r.gx("gx changelog");
    assert!(out.contains("add b") && !out.contains("- one"), "{out}");
    let (out, code) = r.gx("gx release --push");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("v0.1.1"), "{out}");
    assert!(r
        .git(&r.dir.join("remote.git"), &["tag"])
        .contains("v0.1.1"));
    let (out, code) = r.gx("gx release");
    assert_eq!(code, 1, "no new commits: {out}");
}

#[test]
fn worktrees_and_many_repos() {
    need_git!();
    let r = Rig::new("wt");
    r.seed();
    let (out, code) = r.gx("gx wt add hotfix");
    assert_eq!(code, 0, "{out}");
    assert!(r.dir.join("work-hotfix").exists());
    let (out, _) = r.gx("gx wt list");
    assert!(out.contains("hotfix"), "{out}");
    let (out, code) = r.gx_in("work", &format!("gx repos {}", r.dir.display()));
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("work") && out.contains("other"), "{out}");
    let (out, code) = r.gx_in("work", &format!("gx all status {}\npwd", r.dir.display()));
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("== ") && out.contains("3 repositories") || out.contains("repositories"),
        "{out}"
    );
    assert!(
        out.trim_end()
            .ends_with(&format!("{}", r.dir.join("work").display())),
        "cwd restored: {out}"
    );
}

#[test]
fn branches_stash_and_switch_keep_work() {
    need_git!();
    let r = Rig::new("br");
    r.seed();
    r.gx("gx new topic");
    r.write("t.txt", "t\n");
    r.gx("gx save topic -a");
    r.gx("gx switch main");
    r.write("a.txt", "dirty\n");
    let (out, code) = r.gx("gx switch topic");
    assert_eq!(code, 0, "{out}");
    assert_eq!(r.read("a.txt"), "dirty\n");
    let (out, _) = r.gx("gx branches");
    assert!(
        out.contains("topic") && out.contains("main") && out.contains("BRANCH"),
        "{out}"
    );
    let (out, _) = r.gx("gx stash \"parked\"\ngx stash list");
    assert!(out.contains("parked"), "{out}");
}

#[test]
fn module_fires_hooks_and_info() {
    need_git!();
    let r = Rig::new("hook");
    r.seed();
    r.write("h.txt", "h\n");
    let (out, code) = r.gx("hook add gx:saved echo\ngx save hooked -a");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.lines().any(|l| l.split_whitespace().count() == 2
            && l.ends_with("main")
            && !l.starts_with("gx:")),
        "{out}"
    );
    let (out, _) = r.gx("info git --json");
    assert!(out.contains("\"branch\"") && out.contains("main"), "{out}");
}

#[test]
fn outside_a_repo_is_an_error() {
    need_git!();
    let r = Rig::new("none");
    let module = env!("CARGO_BIN_EXE_ish-module-git");
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("-c")
        .arg(format!("module load {module}\ngx status"))
        .current_dir(&r.dir)
        .env("INTENTSHELL_HOME", r.dir.join("home"))
        .env("GIT_CEILING_DIRECTORIES", r.dir.parent().unwrap())
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("not inside a git repository"), "{text}");
}

#[test]
fn prompt_hook_and_info_provider() {
    need_git!();
    let r = Rig::new("prompt");
    r.seed();
    let (out, _) = r.gx("gx prompt on\nhook run prompt\necho P=$PROMPT_EXTRA\ninfo git");
    assert!(out.contains("P= (main)"), "{out}");
    assert!(out.contains("branch") && out.contains("main"), "{out}");
}
