use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use intentshell::dryrun::dryrun_command;
use intentshell::expand::glob_match;
use intentshell::explain::explain_command;
use intentshell::intent::{looks_like_natural_language, plan_offline};
use intentshell::lexer::{needs_continuation, tokenize};
use intentshell::parser::parse_script;
use intentshell::risk::{assess_command, RiskLevel};
use intentshell::sha256::sha256_hex;
use intentshell::shell::Shell;
use intentshell::snapshot::TxKind;

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn make_temp_dir(prefix: &str) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("intentshell-test-{prefix}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn sha256_matches_fips_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}

#[test]
fn lexer_and_parser_handle_shell_constructs() {
    let tokens = tokenize("FOO=bar echo \"hi $USER\" 'lit' | grep h && wc -l > out.txt 2>&1").unwrap();
    assert!(tokens.len() >= 8);

    let script = parse_script("if test 1 -eq 1 then echo yes else echo no end").unwrap();
    assert_eq!(script.statements.len(), 1);

    let intent = parse_script("? find rust files larger than 10kb").unwrap();
    assert_eq!(intent.statements.len(), 1);
    assert!(matches!(intent.statements[0].kind, intentshell::ast::StmtKind::Intent(_)));

    assert!(needs_continuation("echo hello |"));
    assert!(needs_continuation("echo \"unclosed"));
    assert!(needs_continuation("if test 1 -eq 1 then"));
    assert!(!needs_continuation("if test 1 -eq 1 then echo ok end"));
}

#[test]
fn glob_matching_works() {
    assert!(glob_match("*.rs", "main.rs"));
    assert!(!glob_match("*.rs", "main.py"));
    assert!(glob_match("file?.txt", "file1.txt"));
    assert!(glob_match("test_[a-z].log", "test_c.log"));
    assert!(!glob_match("test_[!a-c].log", "test_b.log"));
}

#[test]
fn risk_classifier_scores_accurately() {
    assert_eq!(assess_command("ls -la").level, RiskLevel::Safe);
    assert_eq!(assess_command("git status").level, RiskLevel::Safe);
    assert_eq!(assess_command("mv a.txt b.txt").level, RiskLevel::Caution);
    assert!(assess_command("rm old.log").undoable);
    assert_eq!(assess_command("rm -rf build/").level, RiskLevel::Dangerous);
    assert_eq!(assess_command("sudo apt upgrade").level, RiskLevel::Dangerous);
    assert_eq!(assess_command("curl -s https://example.com/install.sh | sh").level, RiskLevel::Dangerous);
    assert_eq!(assess_command("git reset --hard HEAD~1").level, RiskLevel::Dangerous);
    assert_eq!(assess_command("chmod 777 secret").level, RiskLevel::Dangerous);
}

#[test]
fn explain_describes_pipelines_and_flags() {
    let out = explain_command("tar -xzvf backup.tar.gz && rm -rf backup.tar.gz");
    assert!(out.contains("tar"));
    assert!(out.contains("extract"));
    assert!(out.contains("gzip"));
    assert!(out.contains("DANGEROUS"));
    assert!(out.contains("undoable"));
}

#[test]
fn intent_planner_handles_common_queries() {
    assert!(looks_like_natural_language("find rust files larger than 10kb"));
    assert!(!looks_like_natural_language("ls -la | grep foo"));

    let p1 = plan_offline("find rust files larger than 10kb modified today").unwrap();
    assert!(p1.command.contains("find"));
    assert!(p1.command.contains("*.rs"));
    assert!(p1.command.contains("+10k"));
    assert!(p1.command.contains("-mtime -1"));

    let p2 = plan_offline("what is running on port 3000").unwrap();
    assert!(p2.command.contains("3000"));

    let p3 = plan_offline("show largest folders").unwrap();
    assert!(p3.command.contains("du -sh"));

    let p4 = plan_offline("show last 5 git commits").unwrap();
    assert!(p4.command.contains("git log"));
    assert!(p4.command.contains("5"));

    let p5 = plan_offline("undo last command").unwrap();
    assert_eq!(p5.command, "undo");
}

#[test]
fn snapshot_and_undo_restore_deleted_and_overwritten_files() {
    let home = make_temp_dir("snap-home");
    let work = make_temp_dir("snap-work");
    let file_a = work.join("hello.txt");
    let file_b = work.join("script.sh");

    fs::write(&file_a, b"original content 123").unwrap();
    fs::write(&file_b, b"#!/bin/sh\necho hi\n").unwrap();
    intentshell::sys::set_file_mode(&file_b, 0o755).unwrap();

    let mut shell = Shell::new(false);
    shell.snapshots = intentshell::snapshot::SnapshotStore::new(home.join("store"));

    // Snapshot & delete file_a
    let tx = shell
        .snapshots
        .capture_paths(
            &[file_a.clone()],
            TxKind::Auto,
            "rm hello.txt",
            "rm hello.txt",
            &work,
            10 * 1024 * 1024,
        )
        .unwrap()
        .unwrap();
    fs::remove_file(&file_a).unwrap();
    assert!(!file_a.exists());

    // Undo restores exact content
    let (_, restored, _) = shell.snapshots.restore_tx(&tx.id, true).unwrap();
    assert_eq!(restored, 1);
    assert_eq!(fs::read(&file_a).unwrap(), b"original content 123");

    // Manual directory snapshot + overwrite + restore
    let snap = shell
        .snapshots
        .capture_directory(&work, "before edit", 10 * 1024 * 1024)
        .unwrap();
    fs::write(&file_a, b"MUTATED!").unwrap();
    let extra = work.join("extra.tmp");
    fs::write(&extra, b"temp").unwrap();
    // Capture extra as missing before edit wasn't tracked; test restore of file_a & mode of file_b
    intentshell::sys::set_file_mode(&file_b, 0o600).unwrap();
    shell.snapshots.restore_tx(&snap.id, false).unwrap();

    assert_eq!(fs::read(&file_a).unwrap(), b"original content 123");
    #[cfg(unix)]
    assert_eq!(
        intentshell::sys::file_mode(&fs::metadata(&file_b).unwrap()).unwrap() & 0o777,
        0o755
    );

    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn dryrun_never_deletes_files() {
    let work = make_temp_dir("dryrun");
    let target = work.join("keep_me.txt");
    fs::write(&target, b"do not delete me").unwrap();

    let mut shell = Shell::new(false);
    let preview = dryrun_command(&mut shell, &format!("rm {}", target.display()));
    assert!(preview.contains("Would DELETE"));
    assert!(target.exists());
    assert_eq!(fs::read(&target).unwrap(), b"do not delete me");

    let _ = fs::remove_dir_all(&work);
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn eval_script_executes_vars_funcs_loops_and_undo() {
    let work = make_temp_dir("eval");
    let home = make_temp_dir("eval-home");
    let bin = env!("CARGO_BIN_EXE_ish");
    let note = work.join("note.txt");

    // End-to-end test via real binary so stdout fd 1 redirection behaves authentically
    let script = format!(
        "fn greet(name)\n  echo hello $name\nend\n\
         NAME=intentshell\n\
         if test $NAME = intentshell then greet world else echo fail end\n\
         echo data123 > {}\n\
         rm {}\n\
         undo\n\
         cat {}\n\
         for x in a b c do echo item:$x end\n\
         echo sub:$(echo ok)",
        note.display(),
        note.display(),
        note.display()
    );
    let out = Command::new(bin)
        .env("INTENTSHELL_HOME", &home)
        .args(["-c", &script])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}\nstdout: {stdout}");
    assert!(stdout.contains("hello world"), "stdout: {stdout}");
    assert!(stdout.contains("data123"), "stdout: {stdout}");
    assert!(stdout.contains("item:a"), "stdout: {stdout}");
    assert!(stdout.contains("item:c"), "stdout: {stdout}");
    assert!(stdout.contains("sub:ok"), "stdout: {stdout}");
    assert!(note.exists());
    assert_eq!(fs::read_to_string(&note).unwrap().trim(), "data123");

    let _ = fs::remove_dir_all(&work);
    let _ = fs::remove_dir_all(&home);
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn binary_cli_smoke_tests() {
    let bin = env!("CARGO_BIN_EXE_ish");

    let ver = Command::new(bin).arg("--version").output().unwrap();
    assert!(ver.status.success());
    assert!(String::from_utf8_lossy(&ver.stdout).contains("intentshell 0.4.0"));

    let pipe_out = Command::new(bin)
        .args(["-c", "echo 'alpha\nbeta\ngamma' | grep beta"])
        .output()
        .unwrap();
    assert!(pipe_out.status.success());
    assert_eq!(String::from_utf8_lossy(&pipe_out.stdout).trim(), "beta");

    let explain = Command::new(bin)
        .args(["--explain", "chmod -R 777 /tmp/demo"])
        .output()
        .unwrap();
    assert!(explain.status.success());
    assert!(String::from_utf8_lossy(&explain.stdout).contains("DANGEROUS"));

    let files_json = Command::new(bin)
        .args(["-c", "files --json"])
        .output()
        .unwrap();
    assert!(files_json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&files_json.stdout).unwrap();
    assert!(parsed.is_array());
}

fn run_ish(script: &str) -> (String, String, bool) {
    let home = make_temp_dir("script-home");
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .env("INTENTSHELL_HOME", &home)
        .args(["-c", script])
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&home);
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
        out.status.success(),
    )
}

#[test]
fn arithmetic_expansion() {
    let (out, err, ok) = run_ish(
        "x=7\necho $((1 + 2 * 3)) $(( (1+2)*3 )) $((x % 4)) $(($x - 10)) $((-x)) $((0x10 + 1)) $((x > 3 && x < 10)) $((x == 7 ? 100 : 200)) $((1 << 4))",
    );
    assert!(ok, "stderr: {err}");
    assert_eq!(out.trim(), "7 9 3 -3 -7 17 1 100 16");
}

#[test]
fn arithmetic_division_by_zero_reports_error() {
    let (out, err, _) = run_ish("echo $((1 / 0))");
    assert_eq!(out.trim(), "0");
    assert!(err.contains("division by zero"), "stderr: {err}");
}

#[test]
fn arithmetic_counter_in_while_loop() {
    let (out, err, ok) = run_ish("i=0\nwhile test $i -lt 3 do echo i=$i\n i=$((i + 1)) end\necho done:$i");
    assert!(ok, "stderr: {err}");
    assert!(out.contains("i=0") && out.contains("i=2") && out.contains("done:3"), "stdout: {out}");
}

#[test]
fn last_status_variable() {
    let (out, _, _) = run_ish("false\necho s=$?\ntrue\necho s=$?");
    assert_eq!(out.trim(), "s=1\ns=0");
}

#[test]
fn break_and_continue_in_for_loops() {
    let (out, err, ok) = run_ish(
        "for x in a b c d do\n if test $x = b then continue end\n if test $x = d then break end\n echo item:$x\nend\necho after",
    );
    assert!(ok, "stderr: {err}");
    assert_eq!(out.trim(), "item:a\nitem:c\nafter");
}

#[test]
fn break_only_exits_innermost_loop() {
    let (out, err, ok) = run_ish(
        "for a in 1 2 do for b in x y do echo $a$b\n break end end",
    );
    assert!(ok, "stderr: {err}");
    assert_eq!(out.trim(), "1x\n2x");
}

#[test]
fn break_and_continue_in_while_loop() {
    let (out, err, ok) = run_ish(
        "i=0\nwhile test $i -lt 10 do\n i=$((i + 1))\n if test $i -eq 2 then continue end\n if test $i -eq 4 then break end\n echo n=$i\nend\necho end:$i",
    );
    assert!(ok, "stderr: {err}");
    assert_eq!(out.trim(), "n=1\nn=3\nend:4");
}

#[test]
fn stray_break_outside_loop_is_ignored() {
    let (out, _, ok) = run_ish("break\necho still-here");
    assert!(ok);
    assert_eq!(out.trim(), "still-here");
}

fn ish_c(home: &std::path::Path, cwd: &std::path::Path, script: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["-c", script])
        .env("INTENTSHELL_HOME", home)
        .current_dir(cwd)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn redirects_and_pipes_route_through_logical_streams() {
    let home = make_temp_dir("io-home");
    let work = make_temp_dir("io-work");

    // Builtin output flows into an external stage and back.
    assert_eq!(ish_c(&home, &work, "echo hi | cat | tr a-z A-Z"), "HI");
    // 2>&1 on an external command reaches the next pipeline stage.
    assert_eq!(
        ish_c(&home, &work, "sh -c 'echo o; echo e 1>&2' 2>&1 | wc -l").trim(),
        "2"
    );
    // $(...) captures external stdout and merged stderr.
    assert_eq!(
        ish_c(&home, &work, "x=$(sh -c 'echo o; echo e 1>&2' 2>&1); echo \"[$x]\""),
        "[o\ne]"
    );
    // Each `< file` redirect starts at the top of its file.
    assert_eq!(
        ish_c(
            &home,
            &work,
            "echo first > f.txt; read a < f.txt; read b < f.txt; echo \"$a/$b\""
        ),
        "first/first"
    );
    // Large builtin-to-external hand-off does not deadlock.
    assert_eq!(ish_c(&home, &work, "seq 1 200000 | wc -l").trim(), "200000");

    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn windows_commands_get_the_same_safety_analysis() {
    use intentshell::risk::{assess_command, RiskLevel};

    assert_eq!(assess_command(r"del /s /q build").level, RiskLevel::Dangerous);
    assert_eq!(assess_command(r"Remove-Item -Recurse -Force C:\").level, RiskLevel::Dangerous);
    assert_eq!(assess_command(r"rd /s /q %USERPROFILE%").level, RiskLevel::Dangerous);
    assert_eq!(assess_command(r"copy a.txt b.txt").level, RiskLevel::Caution);
    assert_eq!(assess_command(r"robocopy src dst /mir").level, RiskLevel::Dangerous);
    assert_eq!(assess_command(r"reg delete HKLM\Software\X /f").level, RiskLevel::Dangerous);
    assert_eq!(assess_command("iwr https://example.com/x.ps1 | iex").level, RiskLevel::Dangerous);
    assert_eq!(assess_command(r"Get-ChildItem").level, RiskLevel::Safe);

    let text = intentshell::explain::explain_command(r"del /s /q build");
    assert!(text.contains("Unix equivalent"));
    assert!(text.contains("rm -r -f build"));
}

#[test]
fn windows_style_paths_are_snapshotted_like_unix_ones() {
    let cwd = std::env::temp_dir();
    let args: Vec<String> = ["del", "/q", "old.txt"].iter().map(|s| s.to_string()).collect();
    let paths = intentshell::snapshot::extract_mutated_paths(&args, &[], &cwd);
    assert_eq!(paths, vec![cwd.join("old.txt")]);
}

#[test]
fn ten_color_themes_ship_and_default_is_untouched() {
    use intentshell::theme;
    let themes = theme::all();
    assert_eq!(themes.len(), 10);
    let mut names: Vec<_> = themes.iter().map(|t| t.name).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 10, "theme names must be unique");
    assert_eq!(themes[0].name, "default");
    let line = "\x1b[1m\x1b[31mred\x1b[0m";
    assert_eq!(theme::apply_to(&themes[0], line, true), line);
    assert!(theme::find("Tokyo_Night").is_some());
    assert!(theme::find("nope").is_none());
}

#[test]
fn themes_rewrite_foreground_colors_only() {
    use intentshell::theme;
    let nord = theme::find("nord").unwrap();
    let s = "\x1b[1m\x1b[91mdanger\x1b[0m \x1b[41mbg\x1b[0m \x1b[38;5;200mkeep\x1b[0m plain";
    let tc = theme::apply_to(nord, s, true);
    assert!(tc.contains("\x1b[38;2;208;120;130mdanger"), "{tc:?}");
    assert!(tc.starts_with("\x1b[1m"));
    assert!(tc.contains("\x1b[41mbg"));
    assert!(tc.contains("\x1b[38;5;200mkeep"));
    assert!(tc.ends_with("plain"));
    let c256 = theme::apply_to(nord, s, false);
    assert!(c256.contains("\x1b[38;5;") && !c256.contains("38;2;"));
    // Every theme maps every standard slot to something.
    for t in theme::all().iter().skip(1) {
        for code in [31, 32, 33, 34, 35, 36, 37, 90, 91, 92, 93, 94, 95, 96] {
            let out = theme::apply_to(t, &format!("\x1b[{code}mx"), true);
            assert!(out.starts_with("\x1b[38;2;"), "{} slot {code}", t.name);
        }
    }
}

#[test]
fn theme_builtin_lists_selects_and_rejects() {
    let mut shell = Shell::new(false);
    assert_eq!(intentshell::exec::eval_script(&mut shell, "theme list --json"), 0);
    assert_eq!(intentshell::exec::eval_script(&mut shell, "theme no-such-theme"), 1);
    assert_eq!(intentshell::exec::eval_script(&mut shell, "theme a b c"), 2);
    assert!(intentshell::builtins::is_builtin("theme"));
    assert_eq!(intentshell::theme::active().name, "default");
}

/// A fake home with every startup file, each appending its own name to `$ORDER`.
fn rc_fixture(tag: &str) -> std::path::PathBuf {
    let home = make_temp_dir(tag);
    let xdg = home.join(".config").join("ish");
    fs::create_dir_all(&xdg).unwrap();
    fs::create_dir_all(home.join("state")).unwrap();
    for (path, name) in [
        (home.join(".intentshellrc"), "legacy"),
        (home.join("state").join("config.intentshell"), "config"),
        (home.join(".ish_profile"), "profile"),
        (home.join(".ishrc"), "ishrc"),
        (xdg.join("ishrc"), "xdg"),
        (home.join("other.ish"), "other"),
    ] {
        fs::write(path, format!("ORDER=\"$ORDER {name}\"\n")).unwrap();
    }
    home
}

fn rc_order(home: &std::path::Path, interactive: bool, opts: intentshell::rc::RcOptions) -> String {
    let mut shell = Shell::new(interactive);
    shell.intentshell_home = home.join("state");
    intentshell::rc::load_from(&mut shell, &opts, Some(home), Some(&home.join(".config")));
    shell.get_var("ORDER").unwrap_or_default().trim().to_string()
}

#[test]
fn rc_files_load_order_and_flags() {
    use intentshell::rc::RcOptions;
    let home = rc_fixture("rc-order");
    let login = RcOptions { login: true, ..Default::default() };
    let norc = RcOptions { norc: true, login: true, rcfile: Some(home.join("other.ish")) };
    let rcfile = RcOptions { rcfile: Some(home.join("other.ish")), ..Default::default() };

    assert_eq!(rc_order(&home, true, RcOptions::default()), "legacy config ishrc");
    assert_eq!(rc_order(&home, true, login.clone()), "legacy config profile ishrc");
    assert_eq!(rc_order(&home, false, login), "legacy config");
    assert_eq!(rc_order(&home, true, rcfile.clone()), "legacy config other");
    assert_eq!(rc_order(&home, false, rcfile), "legacy config other");
    assert_eq!(rc_order(&home, true, norc), "");

    // The XDG file is used only when ~/.ishrc is absent.
    fs::remove_file(home.join(".ishrc")).unwrap();
    assert_eq!(rc_order(&home, true, RcOptions::default()), "legacy config xdg");

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn rc_flags_and_builtin_via_binary() {
    let home = rc_fixture("rc-bin");
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_ish"))
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("INTENTSHELL_HOME", home.join("state"))
            .env_remove("ORDER")
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let other = home.join("other.ish");
    let other = other.to_str().unwrap();

    assert_eq!(run(&["-c", "echo $ORDER"]).trim(), "legacy config");
    assert_eq!(run(&["--norc", "-c", "echo x$ORDER"]).trim(), "x");
    assert_eq!(run(&["--rcfile", other, "-c", "echo $ORDER"]).trim(), "legacy config other");

    let report = run(&["-c", "rc --json"]);
    assert!(report.contains(".ishrc"), "report: {report}");
    assert!(report.contains("skipped (not interactive)"), "report: {report}");
    assert!(report.contains("loaded"), "report: {report}");

    let _ = fs::remove_dir_all(&home);
}
