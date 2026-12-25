//! Behavior that `sh` scripts expect, checked by running the `ish` binary.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A directory of its own for one test, used as state and working directory.
fn dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "ish-gaps-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Run `script` with `ish -c` in `d`: (stdout, stderr, status).
fn run_in(d: &PathBuf, script: &str) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["--norc", "-c", script])
        .current_dir(d)
        .env("INTENTSHELL_HOME", d.join("home"))
        .env("INTENTSHELL_AUTO_INTENT", "0")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("ish runs");
    (
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn run(script: &str) -> (String, String, i32) {
    run_in(&dir(), script)
}

fn stdout(script: &str) -> String {
    run(script).0
}

// ---- no silent wrong results ----------------------------------------------

#[test]
fn test_knows_file_access_age_and_combinations() {
    let d = dir();
    std::fs::write(d.join("a"), "x").unwrap();
    let script = "test -r a && test -w a && echo access
test ! -r nope && echo missing
test a -nt nope && test nope -ot a && test a -ef ./a && echo age
test -f a -a 1 -eq 1 && echo and
[ -f nope -o -f a ] && echo or
x=-a; test \"$x\" = -a && echo operand";
    assert_eq!(
        run_in(&d, script).0,
        "access\nmissing\nage\nand\nor\noperand\n"
    );
}

#[test]
fn test_reports_what_it_does_not_understand() {
    let (_, err, status) = run("test -Q file");
    assert_eq!(status, 2);
    assert!(err.contains("unknown operator '-Q'"), "{err}");
    let (_, err, status) = run("test one -eq 1");
    assert_eq!(status, 2);
    assert!(err.contains("not a whole number"), "{err}");
}

#[test]
fn arithmetic_errors_keep_the_command_from_running() {
    let (out, _, status) = run("echo $((1/0)); echo $?");
    assert_eq!((out.as_str(), status), ("1\n", 0));
    let (out, _, status) = run("set -e; x=$((1/0)); echo after");
    assert_eq!((out.as_str(), status), ("", 1));
    assert_eq!(stdout("x=1; x=$((2 +)); echo $x"), "1\n");
    assert_eq!(stdout("for i in $((1/0)); do echo $i; end; echo $?"), "1\n");
}

#[test]
fn unsupported_descriptors_are_an_error() {
    let d = dir();
    let (_, err, status) = run_in(&d, "echo hi 3>f");
    assert_eq!(status, 2);
    assert!(err.contains("'3>' is not supported"), "{err}");
    assert!(!d.join("f").exists());
    run_in(&d, "echo one 1>f; echo two 1>>f");
    assert_eq!(std::fs::read_to_string(d.join("f")).unwrap(), "one\ntwo\n");
}

#[test]
fn set_u_x_and_pipefail_work() {
    let (out, err, status) = run("set -u; echo ${a:-ok}; echo $nope; echo after");
    assert_eq!((out.as_str(), status), ("ok\n", 1));
    assert!(err.contains("nope: unbound variable"), "{err}");

    let (out, err, _) = run("set -x; x=1; echo 'a b'");
    assert_eq!(out, "a b\n");
    assert!(
        err.contains("+ x=1") && err.contains("+ echo 'a b'"),
        "{err}"
    );

    assert_eq!(stdout("false | true; echo $?"), "0\n");
    assert_eq!(stdout("set -o pipefail; false | true; echo $?"), "1\n");
    assert_eq!(run("set -euo pipefail; false | true; echo no").2, 1);
    assert_eq!(run("set -q").2, 2);
}

#[test]
fn set_dashes_replaces_the_arguments() {
    assert_eq!(
        stdout("set -- a 'b c'; echo $# $2; set --; echo $#"),
        "2 b c\n0\n"
    );
}

#[test]
fn printf_has_the_common_conversions() {
    assert_eq!(
        stdout(r"printf '%d|%5s|%-3s|%03d|%x|%.2f|%c|%%\n' 7 ab c 9 255 3.14159 zed"),
        "7|   ab|c  |009|ff|3.14|z|%\n"
    );
    assert_eq!(stdout(r"printf '%s\n' a b"), "a\nb\n");
    assert_eq!(run("printf '%d' abc").2, 1);
}

#[test]
fn special_variables_have_values() {
    let out = stdout("sleep 0 & echo \"$!\"; echo $RANDOM; echo $SECONDS");
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[1].parse::<u32>().is_ok(), "{out}");
    assert!(lines[2].parse::<u32>().unwrap() < 32768, "{out}");
    assert_eq!(lines[3], "0", "{out}");
}

// ---- background jobs ------------------------------------------------------

#[cfg(unix)]
#[test]
fn wait_returns_the_status_of_a_job() {
    let out = stdout("sh -c 'exit 3' & wait %1; echo $?; sleep 0 & wait; echo $?");
    let statuses: Vec<&str> = out.lines().filter(|l| !l.starts_with('[')).collect();
    assert_eq!(statuses, ["3", "0"], "{out}");
}

#[cfg(unix)]
#[test]
fn background_jobs_have_their_own_process_group() {
    let out = stdout("sh -c 'ps -o pgid= -p $$' & wait; sh -c 'ps -o pgid= -p $$'");
    let groups: Vec<&str> = out.lines().skip(1).map(str::trim).collect();
    assert_eq!(groups.len(), 2, "{out}");
    assert_ne!(groups[0], groups[1], "{out}");
}

#[cfg(unix)]
#[test]
fn kill_takes_a_job_number() {
    let out = stdout("sleep 30 & kill %1; wait %1; echo $?");
    assert!(out.ends_with("143\n"), "{out}");
}

// ---- $( ), ( ) and { } ----------------------------------------------------

#[test]
fn command_substitution_changes_nothing_outside() {
    let d = dir();
    std::fs::create_dir(d.join("sub")).unwrap();
    let script = "x=1; fn f() echo old end
y=$(x=2; cd sub; export GAPS_VAR=1; alias hi='echo hi'; fn f() echo new end; set -u; set -- a; echo k)
echo $x $y $# [$GAPS_VAR]; f; echo $nope.
test -d sub && echo same-dir";
    assert_eq!(run_in(&d, script).0, "1 k 0 []\nold\n.\nsame-dir\n");
}

#[test]
fn subshell_keeps_its_changes_and_its_exit() {
    let d = dir();
    std::fs::create_dir(d.join("sub")).unwrap();
    let script = "x=1; (x=2; cd sub; echo $x; exit 3); echo $? $x; test -d sub && echo back
(echo a; echo b) | { read a; read b; echo $b $a; }
(echo to-file) > f; cat f
( (echo nested) )";
    assert_eq!(run_in(&d, script).0, "2\n3 1\nback\nb a\nto-file\nnested\n");
}

#[test]
fn group_runs_in_the_shell() {
    let d = dir();
    let script = "{ x=2; echo a; echo b; } > f; echo $x; cat f
{ echo }; echo {}; }
false || { echo fallback; }";
    assert_eq!(run_in(&d, script).0, "2\na\nb\n}\n{}\nfallback\n");
}

#[test]
fn set_e_and_try_see_a_failed_subshell() {
    assert_eq!(
        run("set -e; (false; echo inside); echo after"),
        (String::new(), String::new(), 1)
    );
    assert_eq!(
        stdout("set -e; (false; echo inside) || echo caught"),
        "inside\n"
    );
    assert_eq!(
        stdout("try (false; echo no) catch echo caught end"),
        "caught\n"
    );
}

#[test]
fn stray_parentheses_are_errors() {
    for script in ["echo a )", "x=(a b)", "((i++))", "( )", "(echo a"] {
        assert_eq!(run(script).2, 2, "{script}");
    }
}

#[test]
fn risk_rating_looks_inside_parentheses_and_braces() {
    use intentshell::risk::{assess_command, RiskLevel};
    for line in ["(sudo ls)", "{ sudo ls; }", "( (sudo ls) )"] {
        assert_eq!(assess_command(line).level, RiskLevel::Dangerous, "{line}");
    }
}
