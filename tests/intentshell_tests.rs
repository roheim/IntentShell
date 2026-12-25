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
    let dir = std::env::temp_dir().join(format!(
        "intentshell-test-{prefix}-{}-{n}",
        std::process::id()
    ));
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
    let tokens =
        tokenize("FOO=bar echo \"hi $USER\" 'lit' | grep h && wc -l > out.txt 2>&1").unwrap();
    assert!(tokens.len() >= 8);

    let script = parse_script("if test 1 -eq 1 then echo yes else echo no end").unwrap();
    assert_eq!(script.statements.len(), 1);

    let intent = parse_script("? find rust files larger than 10kb").unwrap();
    assert_eq!(intent.statements.len(), 1);
    assert!(matches!(
        intent.statements[0].kind,
        intentshell::ast::StmtKind::Intent(_)
    ));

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
    assert_eq!(
        assess_command("sudo apt upgrade").level,
        RiskLevel::Dangerous
    );
    assert_eq!(
        assess_command("curl -s https://example.com/install.sh | sh").level,
        RiskLevel::Dangerous
    );
    assert_eq!(
        assess_command("git reset --hard HEAD~1").level,
        RiskLevel::Dangerous
    );
    assert_eq!(
        assess_command("chmod 777 secret").level,
        RiskLevel::Dangerous
    );
    assert_eq!(assess_command("echo oops >&2").level, RiskLevel::Safe);
    assert!(assess_command("make >build.log 2>&1").undoable);
}

#[test]
fn explain_describes_pipelines_and_flags() {
    let out = explain_command("tar -xzvf backup.tar.gz && rm -rf backup.tar.gz");
    assert!(out.contains("tar"));
    assert!(out.contains("extract"));
    assert!(out.contains("gzip"));
    assert!(out.contains("DANGEROUS"));
    assert!(out.contains("undoable"));
    assert!(explain_command("echo oops >&2").contains("send stdout to stderr"));
}

#[test]
fn intent_planner_handles_common_queries() {
    assert!(looks_like_natural_language(
        "find rust files larger than 10kb"
    ));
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
            std::slice::from_ref(&file_a),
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
    assert!(String::from_utf8_lossy(&ver.stdout).contains("intentshell 0.8.0"));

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
    assert_eq!(out.trim(), "", "the command does not run");
    assert!(err.contains("division by zero"), "stderr: {err}");
}

#[test]
fn arithmetic_counter_in_while_loop() {
    let (out, err, ok) =
        run_ish("i=0\nwhile test $i -lt 3 do echo i=$i\n i=$((i + 1)) end\necho done:$i");
    assert!(ok, "stderr: {err}");
    assert!(
        out.contains("i=0") && out.contains("i=2") && out.contains("done:3"),
        "stdout: {out}"
    );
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
    let (out, err, ok) = run_ish("for a in 1 2 do for b in x y do echo $a$b\n break end end");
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
        ish_c(
            &home,
            &work,
            "x=$(sh -c 'echo o; echo e 1>&2' 2>&1); echo \"[$x]\""
        ),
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

    assert_eq!(
        assess_command(r"del /s /q build").level,
        RiskLevel::Dangerous
    );
    assert_eq!(
        assess_command(r"Remove-Item -Recurse -Force C:\").level,
        RiskLevel::Dangerous
    );
    assert_eq!(
        assess_command(r"rd /s /q %USERPROFILE%").level,
        RiskLevel::Dangerous
    );
    assert_eq!(
        assess_command(r"copy a.txt b.txt").level,
        RiskLevel::Caution
    );
    assert_eq!(
        assess_command(r"robocopy src dst /mir").level,
        RiskLevel::Dangerous
    );
    assert_eq!(
        assess_command(r"reg delete HKLM\Software\X /f").level,
        RiskLevel::Dangerous
    );
    assert_eq!(
        assess_command("iwr https://example.com/x.ps1 | iex").level,
        RiskLevel::Dangerous
    );
    assert_eq!(assess_command(r"Get-ChildItem").level, RiskLevel::Safe);

    let text = intentshell::explain::explain_command(r"del /s /q build");
    assert!(text.contains("Unix equivalent"));
    assert!(text.contains("rm -r -f build"));
}

#[test]
fn windows_style_paths_are_snapshotted_like_unix_ones() {
    let cwd = std::env::temp_dir();
    let args: Vec<String> = ["del", "/q", "old.txt"]
        .iter()
        .map(|s| s.to_string())
        .collect();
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
    assert_eq!(
        intentshell::exec::eval_script(&mut shell, "theme list --json"),
        0
    );
    assert_eq!(
        intentshell::exec::eval_script(&mut shell, "theme no-such-theme"),
        1
    );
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
    isolate(&mut shell, &home.join("state"));
    intentshell::rc::load_from(&mut shell, &opts, Some(home), Some(&home.join(".config")));
    shell
        .get_var("ORDER")
        .unwrap_or_default()
        .trim()
        .to_string()
}

#[test]
fn rc_files_load_order_and_flags() {
    use intentshell::rc::RcOptions;
    let home = rc_fixture("rc-order");
    let login = RcOptions {
        login: true,
        ..Default::default()
    };
    let norc = RcOptions {
        norc: true,
        login: true,
        rcfile: Some(home.join("other.ish")),
        ..Default::default()
    };
    let rcfile = RcOptions {
        rcfile: Some(home.join("other.ish")),
        ..Default::default()
    };

    assert_eq!(
        rc_order(&home, true, RcOptions::default()),
        "legacy config ishrc"
    );
    assert_eq!(
        rc_order(&home, true, login.clone()),
        "legacy config profile ishrc"
    );
    assert_eq!(rc_order(&home, false, login), "legacy config");
    assert_eq!(rc_order(&home, true, rcfile.clone()), "legacy config other");
    assert_eq!(rc_order(&home, false, rcfile), "legacy config other");
    assert_eq!(rc_order(&home, true, norc), "");

    // The XDG file is used only when ~/.ishrc is absent.
    fs::remove_file(home.join(".ishrc")).unwrap();
    assert_eq!(
        rc_order(&home, true, RcOptions::default()),
        "legacy config xdg"
    );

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
    assert_eq!(
        run(&["--rcfile", other, "-c", "echo $ORDER"]).trim(),
        "legacy config other"
    );

    let report = run(&["-c", "rc --json"]);
    assert!(report.contains(".ishrc"), "report: {report}");
    assert!(
        report.contains("skipped (not interactive)"),
        "report: {report}"
    );
    assert!(report.contains("loaded"), "report: {report}");

    let _ = fs::remove_dir_all(&home);
}

// ---- modules, hooks and info providers ------------------------------------

/// Point every module/system location into `home` so nothing on the real machine is read.
fn isolate(shell: &mut Shell, home: &std::path::Path) {
    shell.user_module_dirs = vec![home.join("modules")];
    shell.system_module_dirs = Vec::new();
    shell.system_dir = None;
}

fn module_shell(tag: &str) -> (Shell, std::path::PathBuf) {
    let home = make_temp_dir(tag);
    let mut shell = Shell::new(false);
    shell.intentshell_home = home.clone();
    isolate(&mut shell, &home);
    (shell, home)
}

fn write_module(home: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    let dir = home.join("modules").join(name);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("module.ish");
    fs::write(&file, body).unwrap();
    file
}

fn out(shell: &mut Shell, script: &str) -> String {
    intentshell::exec::capture_command_output(shell, script)
}

#[test]
fn module_load_registers_and_unload_removes_everything() {
    use intentshell::exec::eval_script;
    let (mut shell, home) = module_shell("mod-load");
    write_module(
        &home,
        "demo",
        "# description: A demo\n# version: 1.2.3\nNAME_AT_LOAD=\"$MODULE_NAME\"\nfn demo_hi() echo hi end\nalias dh=demo_hi\nfn demo_stats() echo answer=42 end\ninfo register demo demo_stats\nhook add custom:ping demo_hi\n",
    );
    assert_eq!(eval_script(&mut shell, "module load demo"), 0);
    assert_eq!(out(&mut shell, "demo_hi").trim(), "hi");
    assert_eq!(shell.get_var("NAME_AT_LOAD").as_deref(), Some("demo"));
    assert_eq!(out(&mut shell, "info demo.answer").trim(), "42");
    assert_eq!(out(&mut shell, "hook run custom:ping").trim(), "hi");
    // MODULE_DIR / MODULE_NAME only exist while the module file runs.
    assert!(shell.get_var("MODULE_DIR").is_none());
    let m = &shell.modules[0];
    assert_eq!(m.functions, vec!["demo_hi", "demo_stats"]);
    assert_eq!(m.aliases, vec!["dh"]);

    // Loading twice is a no-op; reload runs it again.
    assert_eq!(eval_script(&mut shell, "module load demo"), 0);
    assert_eq!(shell.modules.len(), 1);
    assert_eq!(eval_script(&mut shell, "module reload demo"), 0);
    assert_eq!(shell.modules.len(), 1);

    assert_eq!(eval_script(&mut shell, "module unload demo"), 0);
    assert!(!shell.functions.contains_key("demo_hi"));
    assert!(!shell.aliases.contains_key("dh"));
    assert!(shell.hooks.is_empty());
    assert!(shell.providers.is_empty());
    assert_eq!(eval_script(&mut shell, "module unload demo"), 1);
}

#[test]
fn module_names_and_paths_are_validated() {
    use intentshell::exec::eval_script;
    let (mut shell, home) = module_shell("mod-names");
    assert!(!intentshell::modules::valid_name("../evil"));
    assert!(!intentshell::modules::valid_name(".hidden"));
    assert!(!intentshell::modules::valid_name("a/b"));
    assert!(intentshell::modules::valid_name("my-mod_1.2"));
    assert_eq!(eval_script(&mut shell, "module load ../etc"), 1);
    assert_eq!(eval_script(&mut shell, "module load nothere"), 1);
    // A module is only found in the module directories, never in the cwd.
    fs::write(
        std::env::current_dir().unwrap().join("stray-mod.ish"),
        "echo x\n",
    )
    .ok();
    assert_eq!(eval_script(&mut shell, "module load stray-mod"), 1);
    let _ = fs::remove_file(std::env::current_dir().unwrap().join("stray-mod.ish"));
    // An explicit path works, and the name comes from the file.
    let f = home.join("solo.ish");
    fs::write(&f, "fn solo_f() echo solo end\n").unwrap();
    assert_eq!(
        eval_script(&mut shell, &format!("module load {}", f.display())),
        0
    );
    assert_eq!(shell.modules[0].name, "solo");
    assert_eq!(eval_script(&mut shell, "module new bad/name"), 1);
}

#[test]
fn enabled_modules_autoload_between_config_and_ishrc() {
    use intentshell::rc::RcOptions;
    let home = rc_fixture("mod-autoload");
    let state = home.join("state");
    write_module(&state, "early", "ORDER=\"$ORDER module\"\n");
    fs::write(state.join("modules.enabled"), "early\nmissing\n").unwrap();
    assert_eq!(
        rc_order(&home, true, RcOptions::default()),
        "legacy config module ishrc"
    );
    // --norc skips modules too.
    let norc = RcOptions {
        norc: true,
        ..Default::default()
    };
    assert_eq!(rc_order(&home, true, norc), "");

    let mut shell = Shell::new(true);
    shell.intentshell_home = state.clone();
    isolate(&mut shell, &state);
    intentshell::rc::load_from(
        &mut shell,
        &RcOptions::default(),
        Some(&home),
        Some(&home.join(".config")),
    );
    let kinds: Vec<(&str, String)> = shell
        .rc_report
        .iter()
        .filter(|e| e.kind == "module")
        .map(|e| (e.kind, e.status.label()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("module", "loaded".to_string()),
            ("module", "not found".to_string())
        ]
    );
}

#[cfg(unix)]
#[test]
fn world_writable_modules_are_not_autoloaded() {
    use std::os::unix::fs::PermissionsExt;
    let (mut shell, home) = module_shell("mod-perms");
    let f = write_module(&home, "loose", "fn loose_f() echo x end\n");
    fs::set_permissions(&f, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(intentshell::modules::load(&mut shell, "loose", true).is_err());
    assert!(!shell.functions.contains_key("loose_f"));
    // An explicit load still works (with a warning).
    assert!(intentshell::modules::load(&mut shell, "loose", false).is_ok());
    assert!(shell.functions.contains_key("loose_f"));
}

#[test]
fn enable_and_disable_persist_to_modules_enabled() {
    use intentshell::exec::eval_script;
    let (mut shell, home) = module_shell("mod-enable");
    write_module(&home, "a", "true\n");
    write_module(&home, "b", "true\n");
    assert_eq!(eval_script(&mut shell, "module enable a"), 0);
    assert_eq!(eval_script(&mut shell, "module enable b"), 0);
    assert_eq!(eval_script(&mut shell, "module enable a"), 0);
    assert_eq!(intentshell::modules::enabled(&shell), vec!["b", "a"]);
    assert_eq!(eval_script(&mut shell, "module disable b"), 0);
    assert_eq!(intentshell::modules::enabled(&shell), vec!["a"]);
    assert_eq!(eval_script(&mut shell, "module enable ghost"), 1);
}

#[test]
fn module_new_scaffold_loads_cleanly() {
    use intentshell::exec::eval_script;
    let (mut shell, _home) = module_shell("mod-new");
    assert_eq!(eval_script(&mut shell, "module new my-mod"), 0);
    assert_eq!(eval_script(&mut shell, "module new my-mod"), 1);
    assert_eq!(eval_script(&mut shell, "module load my-mod"), 0);
    assert_eq!(out(&mut shell, "info my_mod.answer").trim(), "42");
    let meta = intentshell::modules::metadata("# description: x y\n# version: 2\nfoo\n");
    assert_eq!(
        (meta.description.as_str(), meta.version.as_str()),
        ("x y", "2")
    );
    assert_eq!(eval_script(&mut shell, "module list --json"), 0);
    assert_eq!(eval_script(&mut shell, "module info my-mod --json"), 0);
}

// Hook functions in these tests keep their results with `declare -g`, not
// `export`: the environment belongs to the whole test process, and a `$(...)` in
// a test running alongside puts it back as it was.
#[test]
fn hooks_run_in_order_with_arguments_and_survive_failures() {
    use intentshell::exec::eval_script;
    let (mut shell, _home) = module_shell("hooks");
    eval_script(
        &mut shell,
        "fn h1(a, b) declare -g HK_LOG=\"$HK_LOG h1:$a:$b:$HOOK_EVENT\" end",
    );
    eval_script(&mut shell, "fn bad() false end");
    eval_script(
        &mut shell,
        "fn h2(a) declare -g HK_LOG=\"$HK_LOG h2:$a\" end",
    );
    for c in [
        "hook add preexec h1",
        "hook add preexec bad",
        "hook add preexec h2",
        "hook add preexec h1",
    ] {
        assert_eq!(eval_script(&mut shell, c), 0);
    }
    assert_eq!(
        shell.hooks["preexec"].len(),
        3,
        "duplicate registration is ignored"
    );
    shell.last_status = 7;
    let failed = intentshell::hooks::run(
        &mut shell,
        "preexec",
        &["it's here".to_string(), "x".to_string()],
    );
    assert_eq!(failed, 1);
    assert_eq!(
        shell.get_var("HK_LOG").unwrap().trim(),
        "h1:it's here:x:preexec h2:it's here"
    );
    assert_eq!(shell.last_status, 7, "hooks must not clobber $?");
    assert!(shell.get_var("HOOK_EVENT").is_none());

    assert_eq!(eval_script(&mut shell, "hook rm preexec bad"), 0);
    assert_eq!(eval_script(&mut shell, "hook rm preexec bad"), 1);
    assert_eq!(eval_script(&mut shell, "hook add nosuchevent h1"), 1);
    assert_eq!(eval_script(&mut shell, "hook add mymod:ready h1"), 0);
    assert!(
        intentshell::hooks::valid_event("chdir")
            && !intentshell::hooks::valid_event("a:")
            && !intentshell::hooks::valid_event("x")
    );
    assert_eq!(eval_script(&mut shell, "hook list --json"), 0);
    assert_eq!(eval_script(&mut shell, "hook events"), 0);
}

#[test]
fn hooks_do_not_recurse() {
    use intentshell::exec::eval_script;
    let (mut shell, _home) = module_shell("hooks-recurse");
    eval_script(&mut shell, "N=0");
    eval_script(&mut shell, "fn bump() N=$((N + 1)) end");
    eval_script(&mut shell, "hook add custom:again bump");
    // While one hook runs, firing another event is a no-op.
    shell.in_hook = true;
    assert_eq!(
        intentshell::hooks::run(&mut shell, "custom:again", &[]),
        0,
        "no hooks run while a hook runs"
    );
    shell.in_hook = false;
    assert_eq!(shell.get_var("N").unwrap(), "0");
}

#[test]
fn chdir_hook_fires_on_cd() {
    use intentshell::exec::eval_script;
    let (mut shell, home) = module_shell("hooks-cd");
    let target = home.join("sub");
    fs::create_dir_all(&target).unwrap();
    let start = std::env::current_dir().unwrap();
    eval_script(&mut shell, "fn seen(old, new) declare -g HK_SEEN=$new end");
    eval_script(&mut shell, "hook add chdir seen");
    assert_eq!(
        eval_script(&mut shell, &format!("cd {}", target.display())),
        0
    );
    let seen = shell.get_var("HK_SEEN").unwrap();
    std::env::set_current_dir(&start).unwrap();
    assert!(seen.ends_with("sub"), "{seen}");
    assert_eq!(eval_script(&mut shell, "cd /definitely/not/here"), 1);
    assert_eq!(
        shell.get_var("HK_SEEN").unwrap(),
        seen,
        "a failed cd fires nothing"
    );
}

#[test]
fn startup_hook_fires_after_rc() {
    let (mut shell, home) = module_shell("hooks-startup");
    write_module(
        &home,
        "boot",
        "fn boot_f() declare -g HK_BOOTED=yes end\nhook add startup boot_f\n",
    );
    fs::write(home.join("modules.enabled"), "boot\n").unwrap();
    shell.load_rc_with(&intentshell::rc::RcOptions {
        norc: false,
        rcfile: None,
        login: false,
        ..Default::default()
    });
    assert_eq!(shell.get_var("HK_BOOTED").as_deref(), Some("yes"));
}

#[test]
fn builtin_info_providers_return_sane_facts() {
    let mut shell = Shell::new(false);
    for name in ["os", "cpu", "memory", "uptime"] {
        let facts =
            intentshell::info::collect(&mut shell, name).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!facts.is_empty(), "{name}");
    }
    let cpus: usize = intentshell::info::get(&mut shell, "cpu.count")
        .unwrap()
        .parse()
        .unwrap();
    assert!(cpus >= 1);
    let total: u64 = intentshell::info::get(&mut shell, "memory.total_bytes")
        .unwrap()
        .parse()
        .unwrap();
    let used: u64 = intentshell::info::get(&mut shell, "memory.used_bytes")
        .unwrap()
        .parse()
        .unwrap();
    assert!(total > 0 && used <= total);
    assert!(intentshell::info::get(&mut shell, "memory.nope").is_err());
    assert!(intentshell::info::get(&mut shell, "nope.x").is_err());
    assert!(intentshell::info::get(&mut shell, "nodot").is_err());
    assert_eq!(out(&mut shell, "info cpu.count").trim(), cpus.to_string());
    for name in ["procs", "disk", "load"] {
        let _ = intentshell::info::collect(&mut shell, name); // may legitimately fail in sandboxes
    }
    for name in [
        "disks",
        "cpuperf",
        "diskio",
        "network",
        "thermal",
        "battery",
        "services",
        "updates",
        "logins",
        "containers",
        "gpu",
    ] {
        let _ = intentshell::info::collect(&mut shell, name); // depend on host tools and hardware; must not panic
    }
    assert!(
        intentshell::builtins::is_builtin("info")
            && intentshell::builtins::is_builtin("hook")
            && intentshell::builtins::is_builtin("module")
    );
}

#[test]
fn custom_providers_cannot_shadow_builtins() {
    use intentshell::exec::eval_script;
    let mut shell = Shell::new(false);
    eval_script(&mut shell, "fn p() echo a=1\n echo b=two end");
    assert_eq!(eval_script(&mut shell, "info register memory p"), 1);
    assert_eq!(eval_script(&mut shell, "info register Bad p"), 1);
    assert_eq!(eval_script(&mut shell, "info register mine p"), 0);
    let json = out(&mut shell, "info mine --json");
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["a"], 1);
    assert_eq!(v["b"], "two");
    assert_eq!(eval_script(&mut shell, "info unregister mine"), 0);
    assert_eq!(eval_script(&mut shell, "info mine"), 1);
    assert_eq!(eval_script(&mut shell, "info"), 0);
    assert_eq!(eval_script(&mut shell, "info a b c"), 2);
}

#[test]
fn standard_module_dirs_per_platform() {
    use intentshell::modules::{standard_dirs, Env, Os};
    use std::path::PathBuf as P;
    let home = P::from("/home/u");
    let e = Env {
        home: Some(home.clone()),
        ..Default::default()
    };

    let (user, system, cfg) = standard_dirs(Os::Linux, &e);
    assert_eq!(user, vec![P::from("/home/u/.local/share/ish/modules")]);
    assert_eq!(
        system,
        vec![
            P::from("/usr/local/share/ish/modules"),
            P::from("/usr/lib/ish/modules")
        ]
    );
    assert_eq!(cfg, Some(P::from("/etc/ish")));
    let xdg = Env {
        xdg_data_home: Some(P::from("/data")),
        ..e.clone()
    };
    assert_eq!(
        standard_dirs(Os::Linux, &xdg).0,
        vec![P::from("/data/ish/modules")]
    );

    let (user, system, _) = standard_dirs(Os::MacOs, &e);
    assert_eq!(
        user,
        vec![
            P::from("/home/u/.local/share/ish/modules"),
            P::from("/home/u/Library/Application Support/ish/modules")
        ]
    );
    assert_eq!(
        system,
        vec![
            P::from("/usr/local/share/ish/modules"),
            P::from("/Library/Application Support/ish/modules")
        ]
    );
    let (user, _, _) = standard_dirs(Os::MacOs, &xdg);
    assert_eq!(user.len(), 3);
    assert!(user.contains(&P::from("/home/u/.local/share/ish/modules")));

    let w = Env {
        local_app_data: Some(P::from("/L")),
        program_files: Some(P::from("/PF")),
        program_data: Some(P::from("/PD")),
        ..Default::default()
    };
    let (user, system, cfg) = standard_dirs(Os::Windows, &w);
    assert_eq!(user, vec![P::from("/L").join("ish").join("modules")]);
    assert_eq!(
        system,
        vec![
            P::from("/PF").join("ish").join("modules"),
            P::from("/PD").join("ish").join("modules")
        ]
    );
    assert_eq!(cfg, Some(P::from("/PD").join("ish")));
}

#[test]
fn user_modules_shadow_system_ones_and_system_config_loads_first() {
    use intentshell::rc::RcOptions;
    let (mut shell, home) = module_shell("mod-system");
    let sys = home.join("sys");
    fs::create_dir_all(sys.join("modules").join("shared")).unwrap();
    shell.system_module_dirs = vec![sys.join("modules")];
    shell.system_dir = Some(sys.clone());
    fs::write(
        sys.join("modules").join("shared").join("module.ish"),
        "export WHICH=system\n",
    )
    .unwrap();
    fs::write(
        sys.join("modules").join("only-sys.ish"),
        "export SYSONLY=1\n",
    )
    .unwrap();
    assert!(intentshell::modules::find(&shell, "shared")
        .unwrap()
        .starts_with(&sys));
    write_module(&home, "shared", "export WHICH=user\n");
    assert!(intentshell::modules::find(&shell, "shared")
        .unwrap()
        .starts_with(home.join("modules")));
    let names: Vec<String> = intentshell::modules::available(&shell)
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, vec!["only-sys", "shared"]);

    // A system config file runs first and a system-wide enabled list loads before the user's.
    fs::write(sys.join("config.intentshell"), "export SYSCFG=1\n").unwrap();
    fs::write(sys.join("modules.enabled"), "only-sys\n").unwrap();
    fs::write(home.join("modules.enabled"), "shared\n").unwrap();
    intentshell::rc::load_from(&mut shell, &RcOptions::default(), None, None);
    let order: Vec<String> = shell
        .rc_report
        .iter()
        .map(|e| format!("{}:{}", e.kind, e.status.label()))
        .collect();
    assert_eq!(
        order,
        vec![
            "system:loaded",
            "config:not found",
            "module:loaded",
            "module:loaded"
        ]
    );
    assert_eq!(shell.get_var("SYSCFG").as_deref(), Some("1"));
    assert_eq!(shell.get_var("SYSONLY").as_deref(), Some("1"));
    assert_eq!(shell.get_var("WHICH").as_deref(), Some("user"));
}

#[test]
fn info_performance_providers_are_listed_and_consistent() {
    let mut shell = Shell::new(false);
    std::env::set_var("INTENTSHELL_INFO_SAMPLE_MS", "50");
    let listed = out(&mut shell, "info --json");
    for name in [
        "disks",
        "cpuperf",
        "diskio",
        "network",
        "thermal",
        "battery",
        "services",
        "updates",
        "logins",
        "containers",
        "gpu",
    ] {
        assert!(listed.contains(&format!("\"{name}\"")), "{name} not listed");
        assert!(intentshell::info::is_builtin(name));
    }
    // existing keys are unchanged
    for key in ["cpu.count", "cpu.model", "disk.mount", "disk.size"] {
        let _ = intentshell::info::get(&mut shell, key);
    }
    if let Ok(d) = intentshell::info::collect(&mut shell, "disks") {
        let get = |k: &str| d.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let total: u64 = get("total_bytes").unwrap().parse().unwrap();
        let used: u64 = get("used_bytes").unwrap().parse().unwrap();
        assert!(total > 0 && used <= total);
        assert!(get("mount0_path").is_some());
    }
    if cfg!(target_os = "linux") {
        let cpus: usize = intentshell::info::get(&mut shell, "cpu.count")
            .unwrap()
            .parse()
            .unwrap();
        let f = intentshell::info::collect(&mut shell, "cpuperf").unwrap();
        let total: f64 = f
            .iter()
            .find(|(k, _)| k == "util_pct")
            .unwrap()
            .1
            .parse()
            .unwrap();
        assert!((0.0..=100.0).contains(&total));
        let cores = f
            .iter()
            .filter(|(k, _)| k.starts_with("cpu") && k.ends_with("_pct"))
            .count();
        assert!(
            cores >= 1 && cores <= cpus.max(1) * 2,
            "per-core keys: {cores}"
        );
        assert!(intentshell::info::get(&mut shell, "diskio.read_iops").is_ok());
        assert!(intentshell::info::get(&mut shell, "network.interfaces").is_ok());
    }
    // they are usable from scripts
    assert_eq!(
        intentshell::exec::eval_script(&mut shell, "x=$(info cpuperf.util_pct)"),
        0
    );
    std::env::remove_var("INTENTSHELL_INFO_SAMPLE_MS");
}

// ---- pipes, redirects and statuses of functions and blocks ------------------

/// Run a script in a fresh directory; stdout only, trailing newlines trimmed.
fn run_in_temp(script: &str) -> String {
    let home = make_temp_dir("lang-home");
    let work = make_temp_dir("lang-work");
    let out = ish_c(&home, &work, script);
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&work);
    out
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn functions_and_blocks_work_in_pipes_and_redirects() {
    assert_eq!(
        run_in_temp("fn f() echo in; sh -c 'echo ext' end\nf | tr a-z A-Z"),
        "IN\nEXT"
    );
    assert_eq!(
        run_in_temp("fn f() echo one end\nf > o; f >> o; cat o"),
        "one\none"
    );
    assert_eq!(
        run_in_temp("for x in b a do echo $x end | sort > o; cat o"),
        "a\nb"
    );
    // Variables set by the last stage are kept.
    assert_eq!(
        run_in_temp("n=0; printf 'a\\nb\\n' | while read l do n=$((n+1)); echo $l end; echo $n"),
        "a\nb\n2"
    );
    // A function in the middle reads the pipe and writes to the next stage.
    assert_eq!(
        run_in_temp("fn up() tr a-z A-Z end\necho hi | up | cat"),
        "HI"
    );
    // Aliases are expanded in pipelines and keep their redirections.
    assert_eq!(
        run_in_temp("alias hi='echo hello'\nhi | tr a-z A-Z; hi > o; cat o"),
        "HELLO\nhello"
    );
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn commands_in_a_while_read_loop_leave_the_remaining_lines() {
    let body = "do sh -c true; echo \"<$l>\" end";
    assert_eq!(
        run_in_temp(&format!("printf '1\\n2\\n3\\n' | while read l {body}")),
        "<1>\n<2>\n<3>"
    );
    assert_eq!(
        run_in_temp(&format!(
            "printf '1\\n2\\n3\\n' > in; while read l {body} < in"
        )),
        "<1>\n<2>\n<3>"
    );
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn pipelines_with_blocks_neither_hang_nor_run_on() {
    // The writer stops when its reader is gone.
    assert_eq!(run_in_temp("while true do echo y end | head -1"), "y");
    assert_eq!(
        run_in_temp("while true do sh -c 'echo z' end | head -1"),
        "z"
    );
    assert_eq!(run_in_temp("yes | while read l do echo $l; break end"), "y");
    // More than a pipe holds, through a program between two loops.
    assert_eq!(
        run_in_temp(
            "for i in 1 2 3 do seq 1 50000 end | cat | while read l do last=$l end; echo $last"
        ),
        "50000"
    );
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn functions_and_pipelines_can_be_undone() {
    for change in [
        "fn f() echo new end\nf > o",
        "for x in new do echo $x end > o",
        "echo new | sort > o",
        "echo new | nosuch 2> /dev/null > o",
        "rm o | cat",
    ] {
        let script = format!("echo old > o\n{change}\nundo > /dev/null; cat o");
        assert_eq!(run_in_temp(&script), "old", "{change}");
    }
}

#[test]
fn assignment_takes_the_status_of_its_substitution() {
    assert_eq!(run_in_temp("x=$(false); echo $?"), "1");
    assert_eq!(
        run_in_temp("x=$(true); echo $?; false; y=1; echo $?"),
        "0\n0"
    );
    // `exit` leaves only the substitution.
    assert_eq!(run_in_temp("x=$(exit 4) || echo \"failed $?\""), "failed 4");
    assert_eq!(
        run_in_temp("fn f() echo out; return 3 end\nx=$(f); echo \"$x $?\""),
        "out 3"
    );
}

#[test]
fn control_words_work_after_and_or() {
    assert_eq!(
        run_in_temp("fn f() false || return 3; echo no end\nf; echo $?"),
        "3"
    );
    assert_eq!(
        run_in_temp("for i in 1 2 3 do test $i = 2 && continue; echo $i end"),
        "1\n3"
    );
    assert_eq!(
        run_in_temp("for i in 1 2 3 do test $i = 2 && break; echo $i end"),
        "1"
    );
    // `end` closes the block instead of being the value.
    assert_eq!(run_in_temp("fn f() false; return end\nf; echo $?"), "1");
    assert!(needs_continuation("cat f | while read l do"));
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn stderr_redirects_follow_posix_order() {
    let (out, err, _) = run_ish("echo a >&2; echo b 1>&2; echo c");
    assert_eq!((out.as_str(), err.as_str()), ("c\n", "a\nb\n"));
    let e = "fn e() echo E >&2; echo O end\n";
    assert_eq!(run_in_temp(&format!("{e}e 2> /dev/null")), "O");
    assert_eq!(
        run_in_temp(&format!("{e}x=$(e 2>&1 > /dev/null); echo \"[$x]\"")),
        "[E]"
    );
    assert_eq!(run_in_temp(&format!("{e}e > o 2>&1; cat o")), "E\nO");
    assert_eq!(run_in_temp(&format!("{e}e 2>&1 | sort | tr EO eo")), "e\no");
}

#[test]
fn all_arguments_stay_separate_words() {
    let show = "fn show() for a in \"$@\" do echo \"[$a]\" end end\n";
    assert_eq!(
        run_in_temp(&format!("{show}show a 'b c' ''")),
        "[a]\n[b c]\n[]"
    );
    // Passed on unchanged, and nothing at all when there are none.
    assert_eq!(
        run_in_temp(&format!("{show}fn pass() show $@ end\npass a 'b c'; pass")),
        "[a]\n[b c]"
    );
    assert_eq!(
        run_in_temp("fn f() for a in \"$*\" do echo \"[$a]\" end end\nf a 'b c'"),
        "[a b c]"
    );
    assert_eq!(run_in_temp("fn f() x=$@; echo \"$x\" end\nf a b"), "a b");
    assert_eq!(
        run_in_temp(&format!("{show}fn f() show \"<$@>\" end\nf a b")),
        "[<a]\n[b>]"
    );
}

// ---- string operators, match, lists, try, table filters ----------------------

#[test]
fn string_operators_measure_cut_and_replace() {
    let cases = [
        ("${#x}", "5"),
        ("${f##*/}", "c.tar.gz"),
        ("${f#*/}", "a/b/c.tar.gz"),
        ("${f%/*}", "/a/b"),
        ("${f%%.*}", "/a/b/c"),
        ("${x/l/L}", "heLlo"),
        ("${x//l/L}", "heLLo"),
        ("${x/l}", "helo"),
        ("${f//\\//-}", "-a-b-c.tar.gz"),
        ("${f//[a-c]/_}", "/_/_/_.t_r.gz"),
        ("${x:+set}", "set"),
        ("${no:+set}", ""),
        ("${no:-d$x}", "dhello"),
        ("${no:-${nope:-deep}}", "deep"),
        ("${new:=v}$new", "vv"),
        ("$((${#x} + 1))", "6"),
        // Quoted characters and values of variables are not patterns.
        ("${s%\"*\"*}", "a*b"),
        ("${s#*$star}", "b*c"),
        ("${s//\\*/+}", "a+b+c"),
    ];
    let mut script = String::from("f=/a/b/c.tar.gz; x=hello; s='a*b*c'; star='*'\n");
    let mut want = Vec::new();
    for (expr, value) in cases {
        script.push_str(&format!("echo \"({expr})\" -{expr}-\n"));
        want.push(format!("({value}) -{value}-"));
    }
    assert_eq!(run_in_temp(&script), want.join("\n"));
}

#[test]
fn unsupported_expansions_are_parse_errors() {
    for bad in ["${x@Z}", "${!x[1]}", "${}", "${x~}", "${x[]}"] {
        let err = parse_script(&format!("echo {bad}")).unwrap_err();
        assert!(
            err.to_string().contains("unsupported expansion"),
            "{bad}: {err}"
        );
    }
}

#[test]
fn match_runs_the_first_arm_that_fits() {
    let script = "for f in a.jpg b.png 'x y' c.txt z do match $f
        *.jpg, *.png then echo image
        'x y' then
          if true then echo spaces end
        [cd].* then echo cd
        else echo other
    end end";
    assert_eq!(run_in_temp(script), "image\nimage\nspaces\ncd\nother");
    assert_eq!(
        run_in_temp(
            "match b a then echo a; b then echo b end; false; match z a then echo a end; echo $?"
        ),
        "b\n0"
    );
    // Quoted, escaped and substituted characters are plain text.
    assert_eq!(
        run_in_temp(
            "p='*'; match x $p then echo var; '*' then echo quoted; \\* then echo escaped; ? then echo any end"
        ),
        "any"
    );
    // The arm's status and `return` pass through.
    assert_eq!(
        run_in_temp(
            "fn f(x) match $x a then return 3; b then false end end\nf a; echo $?; f b; echo $?"
        ),
        "3\n1"
    );
    assert!(needs_continuation("match $f\n *.jpg then echo image"));
    assert!(!needs_continuation("match $f *.jpg then echo image end"));
    assert!(parse_script("match x a then echo a").is_err());
    assert!(parse_script("match x echo a end").is_err());
}

#[test]
fn lists_keep_their_items_apart() {
    let show = "fn show() for a in \"$@\" do echo \"[$a]\" end end\n";
    let script = format!(
        "{show}h=[web1 'db 1']; show $h; show \"$h\"
        h=[$h new]; echo ${{#h}} ${{h[0]}} ${{h[-1]}}
        f=[a.txt b.txt]; echo ${{f%.txt}}
        lines=[$(printf 'a b\\nc\\n')]; show $lines
        none=[]; show $none; echo ${{#none}}
        long=[
          one # a comment
          two
        ]
        i=1; echo ${{long[$i]}} ${{long[i-1]}}"
    );
    assert_eq!(
        run_in_temp(&script),
        "[web1]\n[db 1]\n[web1 db 1]\n3 web1 new\na b\n[a b]\n[c]\n0\ntwo one"
    );
    // A pattern as a value is still text.
    assert_eq!(run_in_temp("x=[ab]*; echo \"$x\" ${#x}"), "[ab]* 5");
    // Changes in a function stay there, as for any variable.
    assert_eq!(
        run_in_temp("h=[a]; fn f() h=[$h b]; echo ${#h} end\nf; echo ${#h}"),
        "2\n1"
    );
    assert!(needs_continuation("hosts=[web1"));
    assert!(parse_script("x=[a; b]").is_err());
    let (_, err, ok) = run_ish("export h=[a b]");
    assert!(!ok && err.contains("not a name"), "{err}");
}

#[test]
fn try_stops_at_the_first_failing_command() {
    let caught = "catch echo \"caught $?\" end; echo \"after $?\"";
    let run = |body: &str| {
        run_in_temp(&format!(
            "fn f() return 7; echo no end\ntry {body} {caught}"
        ))
    };
    assert_eq!(run("echo a; f; echo no"), "a\ncaught 7\nafter 0");
    assert_eq!(run("echo a"), "a\nafter 0");
    assert_eq!(run("x=$(false); echo no"), "caught 1\nafter 0");
    assert_eq!(
        run("for i in 1 2 do echo $i; false end"),
        "1\ncaught 1\nafter 0"
    );
    // A failure that something tests is not an error.
    assert_eq!(
        run("false || true; if false then echo no end; ! true; false && echo no; echo ok"),
        "ok\nafter 0"
    );
    // Also in a function called from the block, and only up to the inner `try`.
    assert_eq!(
        run_in_temp("fn f() false; echo no end\ntry f; echo no catch echo out end"),
        "out"
    );
    assert_eq!(
        run_in_temp("try try false catch echo in end; echo on catch echo out end"),
        "in\non"
    );
    // Without `catch` the status is the failing command's.
    assert_eq!(
        run_in_temp("fn f() return 7 end\ntry f; echo no end; echo $?"),
        "7"
    );
    assert!(needs_continuation("try false"));
    assert!(parse_script("try false catch echo no").is_err());
}

#[test]
fn set_e_ends_a_script_at_the_first_failure() {
    let (out, _, ok) = run_ish(
        "set -e; false || echo a; if false then echo no end; set +e; false; echo b; set -e; false; echo no",
    );
    assert_eq!((out.as_str(), ok), ("a\nb\n", false));

    // A substitution is a script of its own.
    assert_eq!(
        run_in_temp("echo $(set -e; echo on; false; echo no); false; echo out"),
        "on\nout"
    );

    // Not while startup files run, and not at the prompt.
    let home = make_temp_dir("errexit-home");
    let work = make_temp_dir("errexit-work");
    fs::write(
        home.join("config.intentshell"),
        "set -e\nfalse\nset +e\nX=1\n",
    )
    .unwrap();
    assert_eq!(ish_c(&home, &work, "echo $X; false; echo on"), "1\non");
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&work);
    let mut shell = Shell::new(true);
    intentshell::exec::eval_script(&mut shell, "set -e; false; x=on");
    assert_eq!(shell.get_var("x").as_deref(), Some("on"));
    assert!(shell.should_exit.is_none());
}

#[test]
fn where_and_sort_by_work_on_tables() {
    let home = make_temp_dir("table-home");
    let work = make_temp_dir("table-work");
    fs::write(work.join("big.bin"), vec![0u8; 3 << 20]).unwrap();
    fs::write(work.join("mid.txt"), vec![0u8; 2049]).unwrap();
    fs::write(work.join("two.txt"), vec![0u8; 2048]).unwrap();
    fs::write(work.join("low.txt"), b"x").unwrap();
    fs::create_dir(work.join("sub")).unwrap();
    let names = |script: &str| {
        let text = ish_c(&home, &work, &format!("{script} --json"));
        let rows: Vec<serde_json::Value> =
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{script}: {e}: {text}"));
        rows.iter()
            .map(|r| r["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
            .join(" ")
    };
    // Sizes are compared in bytes: both small files show as 2.0 KB.
    assert_eq!(names("files | where size > 2kb"), "big.bin mid.txt");
    assert_eq!(
        names("files | where size>=2kb and name contains TXT"),
        "mid.txt two.txt"
    );
    assert_eq!(
        names("files | where type = dir or size > 1mb"),
        "sub/ big.bin"
    );
    assert_eq!(names("files | where modified < 1h and size = 1"), "low.txt");
    assert_eq!(
        names("files | sort-by size"),
        "low.txt two.txt mid.txt big.bin sub/"
    );
    assert_eq!(
        names("files | sort-by Size -r"),
        "big.bin mid.txt two.txt low.txt sub/"
    );
    // In a function, a block and an alias, and on JSON text.
    assert_eq!(
        names("fn big() where size > 1mb $@ end\nfiles | big"),
        "big.bin"
    );
    assert_eq!(
        names("alias tiny='where size < 1kb'\nfiles | tiny"),
        "low.txt"
    );
    assert_eq!(
        names("files --json > f.json; where size > 1mb < f.json"),
        "big.bin"
    );
    assert_eq!(
        ish_c(
            &home,
            &work,
            "echo '[{\"a\":3},{\"a\":10}]' | where a > 5 --json"
        )
        .split_whitespace()
        .collect::<String>(),
        "[{\"a\":10}]"
    );
    // Other commands read the table as text.
    assert_eq!(
        ish_c(&home, &work, "files | where size > 1mb | while read l do n=$l; if test \"${l/big/}\" != \"$l\" then echo row end end"),
        "row"
    );
    assert_eq!(ish_c(&home, &work, "files | where nope = 1; echo $?"), "2");
    assert_eq!(ish_c(&home, &work, "echo text | where a = 1; echo $?"), "2");
    let _ = fs::remove_dir_all(&home);
    let _ = fs::remove_dir_all(&work);
}

#[test]
#[cfg_attr(windows, ignore = "needs Unix tools such as sh, cat, grep")]
fn quoted_and_escaped_pattern_characters_are_ordinary() {
    let files = "echo x > ab; echo x > ac; mkdir sub\n";
    assert_eq!(
        run_in_temp(&format!(
            "{files}echo \\* \"*\" a\\* [a]\"*\" a* */; x='*'; echo a$x"
        )),
        "* * a* [a]* ab ac sub/\na*"
    );
    // `rm \*` used to delete every file, and `rm "*"` did through an alias.
    let script = "alias del='rm -f'\nrm -f \\*; del \\* '*' \"a*\"; echo a*";
    assert_eq!(run_in_temp(&format!("{files}{script}")), "ab ac");
}

#[test]
fn alias_arguments_arrive_unchanged() {
    assert_eq!(
        run_in_temp("fn show() for a in \"$@\" do echo \"[$a]\" end end\nalias s='show 1'\ns 'a;b' \"it's\" '' '$x' '~'"),
        "[1]\n[a;b]\n[it's]\n[]\n[$x]\n[~]"
    );
}

#[test]
fn risk_and_explain_understand_blocks_and_table_filters() {
    for block in [
        "for f in * do rm -rf $f end",
        "try rm -rf build catch echo failed end",
        "match $f *.log then rm -rf $f end",
        "if test -d x then echo a; echo b else rm -rf x end",
        "! rm -rf x",
    ] {
        assert_eq!(assess_command(block).level, RiskLevel::Dangerous, "{block}");
    }
    let safe = "for f in a b do echo \"do rm -rf $f\" end";
    assert_eq!(assess_command(safe).level, RiskLevel::Safe);

    // `>` compares here, and only the last one writes to a file.
    let filter = "files | where size > 1mb and name = x";
    assert_eq!(assess_command(filter).level, RiskLevel::Safe);
    assert!(!explain_command(filter).contains("overwrite"));
    let saved = format!("{filter} > big.txt");
    assert_eq!(assess_command(&saved).level, RiskLevel::Caution);
    assert!(explain_command(&saved).contains("overwrite"));
}

#[test]
fn conn_run_is_rated_by_the_command_the_servers_get() {
    use intentshell::risk::{assess_command, assess_remote, RiskLevel::*};
    for (line, level) in [
        ("uptime", Safe),
        ("df -h / 2>/dev/null | grep -v tmpfs", Safe),
        ("systemctl status nginx", Safe),
        ("systemctl restart nginx", Caution),
        ("./deploy.sh", Caution),
        ("sort -o a b", Caution),
        ("uptime & ./x", Caution),
        ("echo x > /etc/motd 2>/dev/null", Caution),
        ("echo x >/dev/null2", Caution),
        ("rm a", Caution),
        ("uptime\nrm -rf /srv", Dangerous),
        ("uptime & rm -rf /srv", Dangerous),
        ("echo $(rm -rf /srv)", Dangerous),
        ("bash -c 'rm -rf /srv'", Dangerous),
        ("cd /srv && sudo ls", Dangerous),
    ] {
        let a = assess_remote(line);
        assert_eq!(a.level, level, "{line}: {:?}", a.reasons);
        assert!(!a.undoable);
    }
    for (line, level) in [
        ("conn run @web -- uptime", Safe),
        ("conn run @web -- uptime | where status != 0", Safe),
        ("conn run @web -- uptime > out.txt", Caution),
        ("conn run @web -- 'rm -rf /srv; ls'", Dangerous),
        ("conn run @web -- $cmd", Caution),
        ("conn list", Safe),
    ] {
        assert_eq!(assess_command(line).level, level, "{line}");
    }
    let a = assess_command("conn run @web -- rm -rf /srv");
    assert!(!a.undoable, "undo does not reach servers");
    let text = intentshell::explain::explain_command("conn run @web -- 'cd /srv && rm -rf x'");
    assert!(text.contains("on each server"), "{text}");
    assert!(text.contains("remove (delete) files"), "{text}");
}

#[test]
fn test_negates_a_file_test() {
    let dir = make_temp_dir("test-not");
    let file = dir.join("f");
    fs::write(&file, "x").unwrap();
    let mut shell = Shell::new(false);
    let mut status = |expr: &str| intentshell::exec::eval_script(&mut shell, expr);
    let (file, none) = (file.display(), dir.join("none"));
    let none = none.display();
    assert_eq!(status(&format!("test ! -f '{none}'")), 0);
    assert_eq!(status(&format!("test ! -f '{file}'")), 1);
    assert_eq!(status(&format!("[ ! -f '{none}' ]")), 0);
    assert_eq!(status(&format!("[ ! -d '{file}' ]")), 0);
    assert_eq!(status("test ! -z ''"), 1);
    assert_eq!(status("test ! -n ''"), 0);
    // With a comparison in the middle, `!` is a plain string.
    assert_eq!(status("test ! = !"), 0);
    assert_eq!(status("test ! = a"), 1);
    assert_eq!(status("test ! a = b"), 0);
    let _ = fs::remove_dir_all(&dir);
}
