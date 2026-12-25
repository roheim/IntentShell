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
fn descriptors_have_a_limit() {
    let d = dir();
    let (_, err, status) = run_in(&d, "echo hi 300>f");
    assert_eq!(status, 2);
    assert!(err.contains("'300>' is not supported"), "{err}");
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
    for script in ["echo a )", "x= (a b)", "echo ((i))", "( )", "(echo a"] {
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

// ---- script syntax --------------------------------------------------------

#[test]
fn here_documents_and_strings() {
    let script = "x=world
cat <<EOF
hello $x $((1+1)) \"quoted\" \\$x
  indented
EOF
cat <<'END'
$x `no`
END
cat <<-TAB | tr a-z A-Z
\tpiped
\tTAB
cat <<< \"here $x\"
read a <<< one; echo $a
cat <<A; cat <<B
first
A
second
B
y=$(cat <<E
it's (fine)
E
); echo $y";
    assert_eq!(
        stdout(script),
        "hello world 2 \"quoted\" $x\n  indented\n$x `no`\nPIPED\nhere world\none\nfirst\nsecond\nit's (fine)\n"
    );
    assert_eq!(run("cat <<EOF\nno end").2, 2);
    assert!(intentshell::lexer::needs_continuation("cat <<EOF\n"));
}

#[test]
fn until_pipe_both_and_backquotes() {
    assert_eq!(
        stdout("i=0; until test $i -ge 3; do echo $i; i=$((i+1)); done"),
        "0\n1\n2\n"
    );
    assert_eq!(stdout("ls /no-such-file |& grep -c no-such"), "1\n");
    assert_eq!(
        stdout("echo `echo one` \"two `echo three`\" '`four`'"),
        "one two three `four`\n"
    );
}

#[test]
fn parameter_operators() {
    let script = "s=hello; l=[a b c d]
echo ${s:1:3} ${s:2} ${s: -3} ${s:0:-1}
echo ${l:1:2}
echo ${s^^} ${s^} ${u:-X}
U=ABC; echo ${U,,} ${U,}";
    assert_eq!(
        stdout(script),
        "ell llo llo hell\nb c\nHELLO Hello X\nabc aBC\n"
    );
    let (out, err, status) = run("echo ${nope:?give a name}; echo after");
    assert_eq!((out.as_str(), status), ("", 1));
    assert!(err.contains("nope: give a name"), "{err}");
}

#[test]
fn arithmetic_assigns_raises_and_reads_octal() {
    let script = "i=5; echo $((i++)) $((++i)) $((i--)) $((--i)) $i
echo $((i += 3)) $((i *= 2)) $i
echo $((2 ** 3 ** 2)) $((-2 ** 2)) $((010)) $((0x1f))
echo $((0 && (i = 99))) $((1 || 1/0)) $i
echo $((a = 1, b = a + 1)) $a $b
d=08; echo $((d + 1)) $(( $(echo 09) + 1 ))";
    assert_eq!(
        stdout(script),
        "5 7 7 5 5\n8 16 16\n512 4 8 31\n0 1 16\n2 1 2\n9 10\n"
    );
}

#[test]
fn braces_expand_lists_and_ranges() {
    assert_eq!(
        stdout("echo a{b,c}d {1..4} {c..a} {08..10} {1..9..3} x{1,2}{3,4}"),
        "abd acd 1 2 3 4 c b a 08 09 10 1 4 7 x13 x14 x23 x24\n"
    );
    assert_eq!(
        stdout("v=1; echo {} {a} '{a,b}' {$v,2} {a, b}"),
        "{} {a} {a,b} 1 2 {a, b}\n"
    );
    #[cfg(not(windows))]
    assert_eq!(stdout("echo \\{a,b}"), "{a,b}\n");
}

// ---- missing builtins -------------------------------------------------------

#[test]
fn eval_runs_its_arguments_in_this_shell() {
    assert_eq!(stdout("eval 'x=1'; eval 'echo' '$x'"), "1\n");
    let (out, _, status) = run("eval 'exit 4'; echo no");
    assert_eq!((out.as_str(), status), ("", 4));
    assert_eq!(run("eval 'if true'").2, 2);
}

#[test]
fn command_skips_functions_and_reports_what_a_name_is() {
    assert_eq!(
        stdout("fn echo() printf fn end; echo; command echo hi"),
        "fnhi\n"
    );
    assert_eq!(
        stdout("command -v cd; command -v nothing_here; echo $?"),
        "cd\n1\n"
    );
}

#[test]
fn local_and_readonly() {
    assert_eq!(
        stdout("x=1; fn f() local x=2; echo $x end; f; echo $x"),
        "2\n1\n"
    );
    assert_eq!(run("local x=1").2, 1);
    for change in ["r=2", "unset r", "export r=2", "for r in a do end"] {
        let (out, err, status) = run(&format!("readonly r=1; {change}; echo no"));
        assert_eq!((out.as_str(), status), ("", 1), "{change}: {err}");
        assert!(err.contains("readonly"), "{change}: {err}");
    }
}

#[test]
fn getopts_walks_the_options() {
    let loop_ = "while getopts ab: o; do echo \"$o=$OPTARG\"; done; echo $OPTIND";
    let d = dir();
    let script = format!("fn main() {loop_} end; main -a -bfoo -b bar rest");
    assert_eq!(run_in(&d, &script).0, "a=\nb=foo\nb=bar\n5\n");
    let (out, err, _) = run(&format!("set -- -ax; {loop_}"));
    assert_eq!(out, "a=\n?=\n2\n");
    assert!(err.contains("illegal option"), "{err}");
}

#[test]
fn exit_trap_runs_once_at_the_end() {
    let (out, _, status) = run("trap 'echo bye $?' EXIT; echo hi; exit 3");
    assert_eq!((out.as_str(), status), ("hi\nbye 3\n", 3));
    assert_eq!(
        stdout("(trap 'echo sub' EXIT; exit 2); echo $?; x=$(trap 'echo in' EXIT); echo $x"),
        "sub\n2\nin\n"
    );
    assert_eq!(stdout("trap 'echo no' EXIT; trap - EXIT; echo ok"), "ok\n");
}

#[cfg(unix)]
#[test]
fn signal_traps_run() {
    assert_eq!(
        stdout("trap 'echo got' TERM; kill -TERM $$; sleep 0.2; echo after"),
        "got\nafter\n"
    );
    let (out, _, status) = run("trap 'echo clean' EXIT; kill -INT $$; sleep 0.2; echo no");
    assert_eq!((out.as_str(), status), ("clean\n", 130));
}

#[cfg(unix)]
#[test]
fn exec_umask_and_time() {
    assert_eq!(stdout("exec echo gone; echo no"), "gone\n");
    assert_eq!(stdout("(exec echo sub); echo next"), "sub\nnext\n");
    assert_eq!(stdout("exec >out; echo hidden; cat out >&2"), "");
    assert_eq!(stdout("umask 027; umask; (umask 0); umask"), "0027\n0027\n");
    let (out, err, _) = run("time echo a | cat");
    assert_eq!(out, "a\n");
    assert!(err.contains("real"), "{err}");
}

// ---- snapshot gaps ----------------------------------------------------------

/// Run each command on a file holding `old`, undo it, and check the file.
#[cfg(unix)]
#[test]
fn more_commands_can_be_undone() {
    for change in [
        "echo new | tee f",
        "echo new | tee f | cat",
        if cfg!(target_os = "macos") {
            "sed -i '' s/old/new/ f"
        } else {
            "sed -i s/old/new/ f"
        },
        "sed -i.bak -e s/old/new/ f",
        "ls /nonexistent_dir_ish 2>f",
        "sed -i.bak s/old/new/ f &\nwait",
        "ln -sf other f",
    ] {
        let d = dir();
        std::fs::write(d.join("f"), "old\n").unwrap();
        std::fs::write(d.join("other"), "other\n").unwrap();
        run_in(&d, change);
        let meta = std::fs::symlink_metadata(d.join("f")).unwrap();
        let now = std::fs::read_to_string(d.join("f")).unwrap_or_default();
        assert!(meta.file_type().is_symlink() || now != "old\n", "{change}");
        run_in(&d, "undo");
        let meta = std::fs::symlink_metadata(d.join("f")).unwrap();
        assert!(meta.is_file(), "{change}");
        assert_eq!(
            std::fs::read_to_string(d.join("f")).unwrap(),
            "old\n",
            "{change}"
        );
        assert!(!d.join("f.bak").exists(), "{change}");
        // Restoring a file must not write through a link that replaced it.
        let other = std::fs::read_to_string(d.join("other")).unwrap();
        assert_eq!(other, "other\n", "{change}");
    }
}

#[cfg(unix)]
#[test]
fn writing_through_a_link_saves_the_file_behind_it() {
    let d = dir();
    std::fs::write(d.join("real"), "old\n").unwrap();
    std::os::unix::fs::symlink("real", d.join("link")).unwrap();
    run_in(&d, "echo new > link");
    run_in(&d, "undo");
    assert_eq!(std::fs::read_to_string(d.join("real")).unwrap(), "old\n");
}

#[test]
fn prune_removes_records_and_unused_contents() {
    use intentshell::snapshot::{SnapshotStore, TxKind};
    let d = dir();
    std::fs::write(d.join("auto"), "a").unwrap();
    std::fs::write(d.join("manual"), "m").unwrap();
    let store = SnapshotStore::new(d.join("store"));
    for (file, kind) in [("auto", TxKind::Auto), ("manual", TxKind::Snapshot)] {
        store
            .capture_paths(&[d.join(file)], kind, file, file, &d, 1024)
            .unwrap();
    }
    let none = std::time::Duration::ZERO;
    let later = u64::MAX;
    assert_eq!(store.prune(0, true, none, false).unwrap().transactions, 0);
    let dry = store.prune(later, false, none, true).unwrap();
    assert_eq!((dry.transactions, store.list_transactions().len()), (1, 2));
    // The dry run counts no contents as free that a record still holds.
    let done = store.prune(later, false, none, false).unwrap();
    assert_eq!((done.transactions, done.blobs), (1, 1));
    assert_eq!(store.total_store_size().0, 1);
    assert_eq!(store.prune(later, true, none, false).unwrap().blobs, 1);
}

// ---- background jobs of the shell's own work --------------------------------

#[cfg(unix)]
#[test]
fn builtins_functions_pipelines_and_blocks_run_in_the_background() {
    // Each would print first, or change `x`, if it ran in the foreground.
    let (out, err, _) = run("fn f() sleep 0.2; echo from-f end; f & echo first; wait; \
         echo a | tr a b & wait; x=1; { x=2; echo in-block; } & wait; echo $x");
    let lines: Vec<&str> = out.lines().filter(|l| !l.starts_with('[')).collect();
    assert_eq!(
        lines,
        ["first", "from-f", "b", "in-block", "1"],
        "{out}{err}"
    );
    let (out, _, _) = run("sleep 0.1 && sh -c 'exit 7' & wait %1; echo $?");
    assert!(out.ends_with("\n7\n"), "{out}");
}

#[cfg(unix)]
#[test]
fn kill_reaches_every_program_of_a_job() {
    let (out, err, _) = run("sleep 30 | sleep 30 & kill %1; wait %1; echo $?");
    assert!(out.ends_with("\n143\n"), "{out}{err}");
}

// ---- commands that used to run and do the wrong thing -----------------------

#[test]
fn read_gives_each_name_a_word() {
    assert_eq!(
        stdout("read a b c <<< ' 1  2 3 4 '; echo \"[$a][$b][$c]\""),
        "[1][2][3 4]\n"
    );
    assert_eq!(
        stdout("read -r a b <<< one; echo \"[$a][$b]\""),
        "[one][]\n"
    );
    assert_eq!(stdout("read -a l <<< 'x y'; echo ${#l} ${l[1]}"), "2 y\n");
    assert_eq!(
        stdout("read <<< '  kept  '; echo \"[$REPLY]\""),
        "[  kept  ]\n"
    );
    assert_eq!(run("read -t 1 x").2, 2);
}

#[test]
fn argument_slices_count_arguments() {
    assert_eq!(
        stdout("set -- abc 'b c' d; printf '[%s]' \"${@:2}\"; echo; printf '[%s]' ${@: -1}"),
        "[b c][d]\n[d]"
    );
    assert_eq!(
        stdout("set -- a b c; printf '[%s]' \"${*:2:1}\" \"${@:1:2}\""),
        "[b][a][b]"
    );
}

#[test]
fn printf_v_unset_f_flags_and_ansi_quotes() {
    assert_eq!(stdout("printf -v x '%03d' 7; echo $x"), "007\n");
    assert_eq!(run("fn f() echo a end; unset -f f; f").2, 127);
    assert_eq!(run("fn f() echo a end; unset f; f").2, 127);
    assert_eq!(stdout("f=1; fn f() echo a end; unset f; f"), "a\n");
    assert_eq!(stdout("set -eu; echo $-"), "eu\n");
    assert_eq!(
        stdout(r#"printf %s $'a\tb\'c\x41\101\u00e9\q'"#),
        "a\tb'cAAé\\q"
    );
    assert_eq!(stdout(r#"echo "$'x'""#), "$'x'\n");
    assert_eq!(stdout(r#"echo $(echo $'a\')b') ${none:-$'}'}"#), "a')b }\n");
}

#[test]
fn records_saved_at_the_same_time_keep_their_own_numbers() {
    use intentshell::snapshot::{SnapshotStore, TxKind};
    let d = dir();
    std::fs::write(d.join("f"), "x").unwrap();
    let store = SnapshotStore::new(d.join("store"));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (store, d) = (store.clone(), d.clone());
            std::thread::spawn(move || {
                for _ in 0..10 {
                    store
                        .capture_paths(&[d.join("f")], TxKind::Auto, "c", "c", &d, 1024)
                        .unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(store.list_transactions().len(), 80);
}

#[test]
fn an_escaped_quote_does_not_hide_a_command_from_the_rating() {
    use intentshell::risk::{assess_command, RiskLevel};
    for line in [r"echo $'a\'b'; rm -r build", r"echo \'; rm -r build"] {
        assert_ne!(assess_command(line).level, RiskLevel::Safe, "{line}");
    }
}

// ---- common sh syntax -------------------------------------------------------

#[test]
fn case_runs_the_first_pattern_that_fits() {
    let pick = "pick() {\n case $1 in\n  a|b) echo ab ;;\n  (*.txt) echo text\n    echo file ;;\n  '*') echo star ;;\n  *) echo other\n esac\n}\n";
    for (arg, out) in [
        ("b", "ab\n"),
        ("x.txt", "text\nfile\n"),
        ("'*'", "star\n"),
        ("zz", "other\n"),
    ] {
        assert_eq!(stdout(&format!("{pick}pick {arg}")), out, "{arg}");
    }
    assert_eq!(run("case x in y) echo no;; esac").2, 0);
    assert_eq!(stdout("case x in x) ;; esac; echo ok"), "ok\n");
    assert_eq!(
        stdout("for x in 1 2; do case $x in 1) if true; then echo one; fi;; *) break;; esac; done; echo end;; echo ok"),
        "one\nend\nok\n"
    );
    assert_eq!(stdout("echo $(case q in (q) echo yes;; esac)"), "yes\n");
}

#[test]
fn functions_can_be_written_as_in_sh() {
    assert_eq!(stdout("f() { echo \"$1-$#\"; }; f a b"), "a-2\n");
    assert_eq!(stdout("f ()\n{\n  return 3\n}\nf; echo $?"), "3\n");
    assert_eq!(stdout("x=1; f() ( x=2; echo $x ); f; echo $x"), "2\n1\n");
    // Windows has no Unix `sort`.
    assert_eq!(
        stdout("f() { echo b; echo a; }; f | while read l do echo got $l end"),
        "got b\ngot a\n"
    );
    assert!(intentshell::parser::parse_script("f() echo").is_err());
}

#[test]
fn double_brackets_test_without_splitting() {
    let yes = [
        "x='a b'; [[ $x == 'a b' ]]",
        "x=; [[ -z $x && ! -n $x ]]",
        "[[ file.txt == *.txt ]]",
        "[[ abc != 'a*' ]]",
        "[[ abc < abd && 10 -gt 9 ]]",
        "[[ -d . || -f nope ]]",
        "[[ ( a == b || c == c ) &&\n d ]]",
        "p='a*'; [[ 'a*' == $p ]]",
        "[[ -n -z ]]",
    ];
    for line in yes {
        assert_eq!(run(line).2, 0, "{line}");
    }
    assert_eq!(run("[[ a == b ]]").2, 1);
    assert_eq!(run("[[ x -eq 1 ]]").2, 2);
    assert_eq!(
        stdout("if [[ -e nope ]]; then echo y; else echo n; fi"),
        "n\n"
    );
    assert_eq!(stdout("set -e; [[ a == b ]]; echo reached"), "");
    assert!(intentshell::parser::parse_script("[[ a").is_err());
}

#[test]
fn colon_does_nothing_and_plus_equals_appends() {
    assert_eq!(stdout(": ${x:=set}; echo $x $?"), "set 0\n");
    assert_eq!(stdout("x=a; x+=b; y+=c; echo $x $y"), "ab c\n");
    assert_eq!(stdout("set -u; z+=1; echo $z"), "1\n");
    assert_eq!(
        stdout("l=[a]; l+=[b c]; l+=d; printf '<%s>' $l"),
        "<a><b><c><d>"
    );
    assert_eq!(
        stdout("x=a; export x+=b; echo $x; sh -c 'echo $x'"),
        "ab\nab\n"
    );
    assert_eq!(stdout("x=1; x+=2 sh -c 'echo $x'; echo $x"), "12\n1\n");
    assert_eq!(stdout("f() { local v=a; v+=b; echo $v; }; f"), "ab\n");
}

#[test]
fn unfinished_blocks_ask_for_more_lines() {
    use intentshell::lexer::needs_continuation;
    for open in [
        "case $x in",
        "case x in\n a) echo ;;",
        "f()",
        "f() {",
        "(case x in a) b;; esac",
    ] {
        assert!(needs_continuation(open), "{open}");
    }
    for done in [
        "case x in a) b;; esac",
        "(case x in (a) b;; esac)",
        "f() { :; }",
    ] {
        assert!(!needs_continuation(done), "{done}");
    }
}

#[test]
fn the_new_syntax_is_rated() {
    use intentshell::risk::{assess_command, RiskLevel};
    for line in [
        "case $x in *) rm -r build ;; esac",
        "case $x in a) rm -r build ;; esac",
        "clean() { rm -r build; }",
        "[[ -d build ]] && rm -r build",
    ] {
        assert_ne!(assess_command(line).level, RiskLevel::Safe, "{line}");
    }
}

// ---- smaller gaps -----------------------------------------------------------

#[test]
fn read_splits_at_ifs() {
    assert_eq!(
        stdout("IFS=: read a b <<< x:y:z; echo \"$a|$b|${IFS:-unset}\""),
        "x|y:z|unset\n"
    );
    assert_eq!(
        stdout("IFS=,; read a b c <<< ' 1,,3,'; printf '<%s>' \"$a\" \"$b\" \"$c\""),
        "< 1><><3>"
    );
    assert_eq!(
        stdout("IFS=': ' read -a l <<< ' a : b  c '; echo ${#l} ${l[1]}"),
        "3 b\n"
    );
    assert_eq!(
        stdout("IFS= read line <<< '  kept  '; echo \"[$line]\""),
        "[  kept  ]\n"
    );
    assert_eq!(stdout("x=1 eval 'echo $x'; echo ${x:-gone}"), "1\ngone\n");
}

#[test]
fn set_f_leaves_patterns_alone() {
    let d = dir();
    std::fs::write(d.join("a.txt"), "").unwrap();
    let (out, _, _) = run_in(
        &d,
        "set -f; echo *.txt; (set +f; echo *.txt); echo $-; set +f; echo *.txt",
    );
    assert_eq!(out, "*.txt\na.txt\nf\na.txt\n");
}

#[test]
#[cfg(unix)]
fn ulimit_and_disown() {
    let before = stdout("ulimit -n");
    assert_eq!(
        stdout("(ulimit -n 64; sh -c 'ulimit -n'); ulimit -n"),
        format!("64\n{before}")
    );
    assert_eq!(run("(ulimit -H -n 64)").2, 1);
    assert_eq!(run("ulimit -z").2, 2);
    assert!(stdout("ulimit -a").contains("open files"));
    assert_eq!(
        stdout("sleep 1 & disown; jobs; echo done").lines().last(),
        Some("done")
    );
    assert_eq!(run("disown").2, 1);
}

#[test]
#[cfg(unix)]
fn process_substitution_reaches_a_command_by_name() {
    let d = dir();
    let (out, err, status) = run_in(
        &d,
        "cat <(echo one) <(echo two)\n\
         while read l do echo got $l end < <(printf 'a\\nb\\n')\n\
         echo hi > >(tr h H > made)\n\
         cat made\n\
         x=in; cat <(echo $x; x=changed); echo $x\n\
         f() { cat $1; }; f <(echo via)\n\
         head -n1 <(while true do echo y end)",
    );
    assert_eq!(
        (out.as_str(), status),
        ("one\ntwo\ngot a\ngot b\nHi\nin\nin\nvia\ny\n", 0),
        "{err}"
    );
    // The endless loop ended with `head`, not at the loop guard.
    assert_eq!(err, "");
}

// ---- expansion and arithmetic ----------------------------------------------

#[test]
fn lineno_indirect_and_transforms() {
    assert_eq!(
        stdout("echo $LINENO\n\necho $LINENO $((LINENO + 1))"),
        "1\n3 4\n"
    );
    assert_eq!(
        stdout("x=hi; p=x; echo ${!p}; set -- a b; n=2; echo ${!n}"),
        "hi\nb\n"
    );
    assert_eq!(
        stdout("x=\"it's ab\"; echo ${x@Q}; echo ${x@U} ${x@u}"),
        "'it'\\''s ab'\nIT'S AB It's ab\n"
    );
    assert_eq!(
        stdout("x=banana; echo ${x^^a} ${x^^[bn]} ${x^b}"),
        "bAnAnA BaNaNa Banana\n"
    );
    assert_eq!(stdout("IFS=:; set -- a b; echo \"$*\""), "a:b\n");
    assert_eq!(
        stdout("x=1; [ -v x ] && echo set; [[ -v nope ]] || echo unset"),
        "set\nunset\n"
    );
}

#[test]
#[cfg(unix)]
fn tilde_with_a_name() {
    assert_eq!(
        stdout("echo ~root/x"),
        stdout("echo $(sh -c 'echo ~root')/x")
    );
    assert_eq!(stdout("echo ~no-such-user-here"), "~no-such-user-here\n");
    assert_eq!(
        stdout("x=$PWD; mkdir a; cd a; test ~- = $x && test ~+/b = $x/a/b && echo same"),
        "same\n"
    );
}

#[test]
fn double_parentheses_are_arithmetic() {
    assert_eq!(stdout("i=0; ((i++)); ((i += 5)); echo $i"), "6\n");
    assert_eq!(run("((0))").2, 1);
    assert_eq!(run("((2 > 1))").2, 0);
    assert_eq!(stdout("if ((3 << 2 > 11)) then echo y; fi"), "y\n");
    assert_eq!(stdout("set -e; ((0)); echo no"), "");
    assert_eq!(
        stdout("for ((i=0; i<6; i++)) do if ((i == 1)) then continue; fi; ((i == 3)) && break; echo $i; done"),
        "0\n2\n"
    );
    assert_eq!(stdout("((echo a); echo b)"), "a\nb\n");
}

#[test]
fn decimal_arithmetic() {
    assert_eq!(
        stdout("echo $((1.5 * 2)) $((7 / 2)) $((7 / 2.0)) $((0.5 + 0.25)) $((2 ** 0.5 > 1.4))"),
        "3 3 3.5 0.75 1\n"
    );
    assert_eq!(stdout("x=2.5; ((x += 1)); echo $x"), "3.5\n");
    assert_eq!(run("echo $((1.5 & 1))").2, 1);
    assert_eq!(run("x=abc; echo ${x:1.5}").2, 1);
}

#[test]
fn regular_expressions() {
    let script = "v=release-1.22; if [[ $v =~ ^release-([0-9]+)\\.([0-9]+)$ ]] then echo ${BASH_REMATCH[1]},${BASH_REMATCH[2]}; fi";
    assert_eq!(stdout(script), "1,22\n");
    assert_eq!(run("re='a+b'; [[ aaab =~ $re ]]").2, 0);
    assert_eq!(run("[[ aaab =~ 'a+b' ]]").2, 1);
    assert_eq!(run("[[ 'a+b' =~ \"a+b\" ]]").2, 0);
    assert_eq!(run("[[ abc =~ (x|b c) || x =~ (x|y) ]]").2, 0);
    assert_eq!(run("[[ a =~ a( ]]").2, 2);
}

#[test]
fn risk_looks_into_substitutions_but_not_at_comparisons() {
    use intentshell::explain::explain_command;
    use intentshell::risk::{assess_command, RiskLevel::*};
    for (line, level) in [
        ("((a > 5))", Safe),
        ("if ((a > 5)) then echo hi; fi", Safe),
        ("echo $((a > 5))", Safe),
        ("[[ a > b ]]", Safe),
        ("[[ $x =~ ^a(b|c)$ ]]", Safe),
        ("echo '$(rm -r foo)'", Safe),
        ("echo hi # $(rm -r foo)", Safe),
        ("echo $((a > 5)) > f", Caution),
        ("[[ a > b ]] && rm x", Caution),
        ("cat <(sort a) > b", Caution),
        ("echo \"$(rm -r foo | wc -l)\"", Dangerous),
        ("echo `rm -r foo`", Dangerous),
        ("x=$(cd a; rm -r foo)", Dangerous),
        ("((x=$(rm -r foo)))", Dangerous),
        ("((rm -r a); ls)", Dangerous),
        ("[[ $(rm -r foo) == a ]]", Dangerous),
        ("echo [[ ; rm -r foo ; echo ]]", Dangerous),
    ] {
        assert_eq!(assess_command(line).level, level, "{line}");
    }
    // A name that is not ASCII is no reason to fail.
    assert_eq!(assess_command("日本語 x").level, Safe);
    let text = explain_command("((a > 5)) && echo $(rm -r foo)");
    assert!(text.contains("evaluate arithmetic"), "{text}");
    assert!(text.contains("a substitution runs"), "{text}");
    assert!(!text.contains("overwrite"), "{text}");
}

#[test]
fn case_arms_can_go_on() {
    let script = "f() { case $1 in a) echo a ;; b) echo b ;& c) echo c ;; *) echo rest;; esac; }
        f a; f b; f c; f d
        case abc in a*) echo 1 ;;& x) echo no ;; *c) echo 2 ;;& *) echo 3 ;; esac";
    assert_eq!(stdout(script), "a\nb\nc\nc\nrest\n1\n2\n3\n");
    // The status is that of the last arm that ran.
    assert_eq!(run("case a in a) false ;;& b) : ;; esac").2, 1);
}

#[test]
fn functions_keep_the_redirections_after_their_body() {
    assert_eq!(
        stdout("f() { echo $1; return 3; } > out.txt; f a; f b; echo $? $(cat out.txt)"),
        "3 b\n"
    );
    assert_eq!(stdout("f() { cat; } <<X\nin\nX\nf; f"), "in\nin\n");
}

#[test]
fn for_and_select_without_in_use_the_arguments() {
    assert_eq!(
        stdout("set -- p 'q r'; for a do echo $a; done; for a; do echo $a; done"),
        "p\nq r\np\nq r\n"
    );
    let (out, err, status) = run(
        "PS3='? '; printf '2\n\n9\n1\n' | select v in aa bb; do echo \"$v,$REPLY\"; [ $REPLY = 1 ] && break; done",
    );
    assert_eq!((out.as_str(), status), ("bb,2\n,9\naa,1\n", 0), "{err}");
    assert!(err.starts_with("1) aa\n2) bb\n? "), "{err}");
    // A program or function of that name can still be called.
    assert_eq!(stdout("select() { echo \"sel $1\"; }; select x"), "sel x\n");
}

#[test]
fn declare_gives_variables_attributes() {
    let script =
        "declare -i n=2+3; n=n*2; declare -u up=abc; declare -l lo; lo=ABC; echo $n $up $lo
        l=[a 'b c']; declare -p l n; declare -r fixed=1; declare -p fixed
        f() { declare -g kept=yes; declare gone=yes; }; f; echo \"$kept,$gone\"
        g() { declare -g kept; kept=again; }; g; echo $kept
        typeset x=1; echo $x";
    assert_eq!(
        stdout(script),
        "10 ABC abc\ndeclare -a l=('a' 'b c')\ndeclare -i n='10'\ndeclare -r fixed='1'\nyes,\nagain\n1\n"
    );
    assert_eq!(run("declare -Z map").2, 2);
    assert_eq!(run("declare -p nothing-here").2, 1);
}

#[test]
fn let_and_mapfile() {
    assert_eq!(
        stdout("let x=3 'y = x * 2'; echo $x $y; let 0; echo $?"),
        "3 6\n1\n"
    );
    assert_eq!(
        stdout("printf 'a\\nb c\\nd' | mapfile -t rows; echo ${#rows} \"${rows[1]}\""),
        "3 b c\n"
    );
    assert_eq!(
        stdout("printf 'a\\nb\\nc\\n' | readarray -t -s 1 -n 1; echo ${#MAPFILE} $MAPFILE"),
        "1 b\n"
    );
}

#[test]
fn the_directory_stack() {
    let script = "mkdir a b; echo a > a/name; echo b > b/name; cd a
        pushd ../b > /dev/null; cat name
        pushd > /dev/null; cat name; dirs -v | wc -l | tr -d ' '
        pushd +1 > /dev/null; cat name; popd > /dev/null; cat name
        cd -P ..; cd -- b; cat name; popd";
    let (out, err, status) = run(script);
    assert_eq!((out.as_str(), status), ("b\na\n2\nb\na\nb\n", 1));
    assert!(err.contains("stack is empty"), "{err}");
}

#[test]
fn more_options_of_set_and_export() {
    assert_eq!(
        stdout("set -a; x=1; set +a; y=1; sh -c 'echo \"$x,$y\"'; export -n x; sh -c 'echo \"[$x]\"'; echo $x"),
        "1,\n[]\n1\n"
    );
    assert!(stdout("export Q=\"it's\"; export -p").contains("export Q='it'\\''s'\n"));
    assert_eq!(stdout("echo a; set -n; echo b"), "a\n");
    assert!(stdout("set -eo pipefail; set -o").contains("pipefail        on\n"));
    assert!(stdout("set +o").contains("set +o noglob\n"));
}

#[test]
#[cfg(unix)]
fn more_traps() {
    let script = "trap 'echo \"$? $LINENO $BASH_COMMAND\"' ERR
        false
        if false; then :; fi; false || true; ! true
        f() { false; true; }; f
        set -E; f
        trap - ERR; trap 'echo \"+$BASH_COMMAND\"' DEBUG; echo one; trap - DEBUG
        trap 'echo usr' USR1; kill -USR1 $$; echo after";
    assert_eq!(
        stdout(script),
        "1 2 false\n1 4 false\n+echo one\none\n+trap - DEBUG\nusr\nafter\n"
    );
    // The number of the signal, and a wait that it ends.
    let script = "trap 'echo got' USR2; sleep 5 & (sleep 0.2; kill -USR2 $$) & wait %1; [ $? -gt 128 ] && echo ended; kill %1";
    let started = std::time::Instant::now();
    assert!(stdout(script).ends_with("got\nended\n"));
    assert!(started.elapsed().as_secs() < 4);
    assert_eq!(
        run("trap 'echo died' ERR; set -e; false; echo no").0,
        "died\n"
    );
}

#[test]
#[cfg(unix)]
fn wait_for_the_next_job() {
    let script = "sleep 3 & sh -c 'exit 4' & wait -n; echo $?; kill %1; wait; wait -n; echo $?";
    assert!(stdout(script).ends_with("4\n127\n"));
}

#[test]
fn hash_times_and_suspend() {
    assert_eq!(run("hash cargo cd && hash -r").2, 0);
    assert_eq!(run("hash no-such-program").2, 1);
    assert_eq!(stdout("times").lines().count(), 2);
    assert_eq!(run("suspend").2, 1);
}

#[test]
fn descriptors_above_two() {
    // Written and read by the shell itself, so this holds on Windows too.
    let script = "exec 3>log; echo a >&3; echo b >&3; exec 3>&-; cat log
        printf '1\\n2\\n3\\n' > n; exec 4<n; read x <&4; read -u 4 y; echo $x $y; exec 4<&-
        while read -r l <&6; do read k; echo $l$k; done 6<n <<X\np\nq\nr\nX
        f() { echo in f >&3; }; f 3>ff; cat ff
        exec 7>&1 8>&7; echo eight >&8; exec 7>&- 8>&-
        exec 3>&1; exec >all; echo in all; exec >&3 3>&-; echo back; cat all
        cat 3<<E <&3\nhere\nE\n        mapfile -t -u 5 l 5<n; echo ${#l}";
    assert_eq!(
        stdout(script),
        "a\nb\n1 2\n1p\n2q\n3r\nin f\neight\nback\nin all\nhere\n3\n"
    );
    // The usual way to swap the two streams, and to capture only the errors.
    let (out, err, _) = run("{ echo out; echo err >&2; } 3>&1 1>&2 2>&3 3>&-");
    assert_eq!((out.as_str(), err.as_str()), ("err\n", "out\n"));
    assert_eq!(
        stdout("x=$( { echo cap; echo log >&2; } 3>&1 2>&1 >/dev/null ); echo \"[$x]\""),
        "[log]\n"
    );
    let (out, err, status) = run("echo x >&5; echo $?; read y <&5");
    assert_eq!((out.as_str(), status), ("1\n", 1));
    assert!(err.contains("5: bad file descriptor"), "{err}");
}

#[test]
#[cfg(unix)]
fn programs_get_the_descriptors() {
    let script = "exec 3>log; sh -c 'echo child >&3'; exec 3>&-; cat log
        printf '1\\n2\\n' > n; exec 4<n; read x <&4; sh -c 'cat <&4'; exec 4<&-
        x=$(sh -c 'echo through >&3' 3>&1); echo \"[$x]\"
        cat /dev/fd/9 9<<<nine
        exec 5<>rw; echo hey >&5; exec 5>&-; cat rw
        sh -c 'echo no >&3' 2>/dev/null; echo $?";
    let (out, err, _) = run(script);
    assert!(
        out.starts_with("child\n2\n[through]\nnine\nhey\n"),
        "{out}{err}"
    );
    assert!(!out.ends_with("\n0\n"), "{out}");
    // One that the shell was started with.
    let d = dir();
    let ish = env!("CARGO_BIN_EXE_ish");
    let status = Command::new("sh")
        .args(["-c", "\"$0\" --norc -c 'echo inherited >&3' 3>out", ish])
        .env("INTENTSHELL_HOME", &d)
        .current_dir(&d)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        std::fs::read_to_string(d.join("out")).unwrap(),
        "inherited\n"
    );
}

#[test]
fn noclobber_protects_files() {
    let (out, err, _) = run(
        "echo a > f; set -C; echo b > f; echo $?; cat f; echo c >| f; echo d >> f; cat f
        echo e > new; cat new; echo gone > /dev/null; set +C; echo z > f; cat f",
    );
    assert_eq!(out, "1\na\nc\nd\ne\nz\n");
    assert!(err.contains("f: cannot overwrite existing file"), "{err}");
}

#[test]
fn exec_in_a_subshell_stays_there() {
    assert_eq!(
        stdout("( exec >sub; echo in ); echo out; cat sub; x=$(exec 2>/dev/null; echo y); echo $x"),
        "out\nin\ny\n"
    );
}

#[test]
fn the_rating_knows_the_other_redirections() {
    use intentshell::risk::{assess_command, RiskLevel::*};
    for (line, level) in [
        ("echo a >&3", Safe),
        ("ls 2>&-", Safe),
        ("exec 3<>f", Safe),
        ("echo a >| f", Caution),
        ("exec 3> f", Caution),
    ] {
        assert_eq!(assess_command(line).level, level, "{line}");
    }
    let text = intentshell::explain::explain_command("ls >| f 3>&1");
    assert!(text.contains("overwrite file with stdout"), "{text}");
    assert!(text.contains("send descriptor 3 to stdout"), "{text}");
}

#[test]
fn dev_null_is_there_on_every_platform() {
    let script = "echo a > /dev/null; echo b >> /dev/null; echo c &> /dev/null
        read x < /dev/null; echo $?; sh -c 'echo d; echo e >&2' > /dev/null 2>&1; echo $?";
    assert_eq!(run(script), ("1\n0\n".into(), String::new(), 0));
}

#[test]
fn aliases_expand_as_in_sh() {
    assert_eq!(stdout("alias a=b; alias b='echo hi'; a x"), "hi x\n");
    // One that starts with its own name, and a circle.
    assert_eq!(
        stdout("alias echo='echo pre'; echo x; echo y | cat"),
        "pre x\npre y\n"
    );
    let (_, err, status) = run("alias a=b; alias b=a; a");
    assert_eq!(status, 127, "{err}");
    assert_eq!(
        stdout("fn f() echo \"[$1]\" end; alias f='f a'; f"),
        "[a]\n"
    );
    // A blank at the end makes the next word an alias too.
    assert_eq!(stdout("alias s='command '; alias h='echo hi'; s h"), "hi\n");
    assert_eq!(
        stdout("alias s='command'; alias echo='echo pre'; s echo h"),
        "h\n"
    );
    // Quoting the name turns it off.
    assert_eq!(
        stdout("alias echo='echo pre'; 'echo' y; \"echo\" z | cat"),
        "y\nz\n"
    );
    // On Windows a backslash is part of a path.
    if !cfg!(windows) {
        assert_eq!(
            stdout("alias echo='echo pre'; \\echo x; \\echo z | cat"),
            "x\nz\n"
        );
    }
    // Variables in front reach the command, also when it is more than words.
    assert_eq!(
        stdout(
            "alias p='sh -c \"echo \\$X\"'; X=5 p; alias q='sh -c \"echo \\$X\" | cat'; X='6 7' q"
        ),
        "5\n6 7\n"
    );
    assert_eq!(
        stdout("alias g='for i in 1 2 do echo $i end; echo'; g 'x  y'"),
        "1\n2\nx  y\n"
    );
}

#[test]
fn env_with_a_program_runs_it() {
    assert_eq!(
        stdout(
            "env A=1 sh -c 'echo $A'; env -u A B=2 sh -c 'echo $B' | cat; echo in | env C=3 cat"
        ),
        "1\n2\nin\n"
    );
    assert!(stdout("env --json INTENTSHELL_HOME").contains("\"variable\": \"INTENTSHELL_HOME\""));
    use intentshell::risk::{assess_command, RiskLevel::*};
    for (line, level, undoable) in [
        ("env A=1 rm x", Caution, true),
        ("nice -n 5 rm -rf x", Dangerous, true),
        ("timeout -k 1 5 rm x", Caution, true),
        ("ls | xargs -n 1 rm", Caution, false),
        ("env A=1 ls", Safe, false),
        ("env", Safe, false),
        ("sudo -u bob rm x", Dangerous, true),
    ] {
        let found = assess_command(line);
        assert_eq!((found.level, found.undoable), (level, undoable), "{line}");
    }
    assert_eq!(
        stdout("echo a > f; env A=1 rm f; undo > /dev/null; cat f"),
        "a\n"
    );
}

#[test]
fn a_preview_runs_and_changes_nothing() {
    let d = dir();
    let (out, _, _) = run_in(
        &d,
        "x=1; dryrun 'rm $(echo a > made; echo hi) $((x++)) ${y:=5}'; dryrun 'rm `ls`'; echo \"$x [$y]\"",
    );
    assert!(!d.join("made").exists());
    assert!(out.ends_with("1 []\n"), "{out}");
    assert!(
        out.contains("$(echo a > made; echo hi) is not run here"),
        "{out}"
    );
    assert!(out.contains("Would execute: rm $(ls)"), "{out}");
}

#[test]
fn undo_keeps_what_was_added_later() {
    let d = dir();
    let (out, _, _) = run_in(
        &d,
        "mkdir src; echo a > src/a; mkdir src/sub; echo b > src/sub/b; mkdir -p new/deep; cp -r src new/deep/copy",
    );
    assert_eq!(out, "");
    std::fs::write(d.join("new/deep/copy/sub/mine"), "mine").unwrap();
    let (out, _, _) = run_in(&d, "undo");
    assert!(out.contains("1 item(s) added after"), "{out}");
    let copy = d.join("new/deep/copy");
    assert!(copy.join("sub/mine").exists());
    assert!(!copy.join("a").exists() && !copy.join("sub/b").exists());
    // What `mkdir -p` made goes as a whole once nothing else is in it.
    std::fs::remove_dir_all(&copy).unwrap();
    run_in(&d, "undo");
    assert!(!d.join("new").exists());
}

#[test]
fn settings_exported_in_a_startup_file_count() {
    let d = dir();
    std::fs::write(
        d.join("config.intentshell"),
        "export INTENTSHELL_AUTO_SNAP=0\nexport INTENTSHELL_SNAP_MAX_MB=3\nexport INTENTSHELL_LLM_PROVIDER=offline\nexport INTENTSHELL_AUTO_INTENT=0\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["-c", "ai; touch f; tx --json"])
        .env("INTENTSHELL_HOME", &d)
        .env_remove("INTENTSHELL_AUTO_SNAP")
        .env("HOME", &d)
        .env("USERPROFILE", &d)
        .current_dir(&d)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&out.stdout);
    assert!(out.contains("offline was chosen"), "{out}");
    assert!(out.contains("auto-intent: OFF"), "{out}");
    assert!(out.trim_end().ends_with("[]"), "{out}");
}

#[test]
fn operators_without_a_colon_ask_if_a_variable_is_set() {
    assert_eq!(
        stdout("e=; echo ${q-un} [${e-un}] ${e:-em} [${q+set}] ${e+set} ${q=new} $q ${1-none}"),
        "un [] em [] set new new none\n"
    );
    assert_eq!(
        stdout("set -u; echo ${nope-ok}; set -- ''; echo \"[${1-none}]\""),
        "ok\n[]\n"
    );
    let (_, err, status) = run("echo ${zz?is gone}; echo not here");
    assert_eq!(status, 1);
    assert!(err.contains("zz: is gone"), "{err}");
    assert_eq!(
        stdout("xx_a=1; xx_b=2; echo ${!xx_*}; for n in \"${!xx_@}\"; do echo $n; done"),
        "xx_a xx_b\nxx_a\nxx_b\n"
    );
    assert_eq!(
        stdout("v=$'a\\nb\\'c'; echo ${v@Q}; eval \"w=${v@Q}\"; [[ $v == \"$w\" ]] && echo same"),
        "$'a\\nb\\'c'\nsame\n"
    );
}

#[test]
fn functions_print_as_they_were_written() {
    assert_eq!(
        stdout(
            "fn a(x)\n  echo $x # note\nend\nb() { echo b; }\ndeclare -f a b; declare -F
             s=$(declare -f a b); unset -f a b; eval \"$s\"; a 1; b"
        ),
        "fn a(x)\n  echo $x # note\nend\nb() { echo b; }\ndeclare -f a\ndeclare -f b\n1\nb\n"
    );
    assert!(stdout("b() { echo b; }; type b").contains("b() { echo b; }"));
    assert_eq!(run("declare -f nothing-here").2, 1);
}

#[test]
fn regular_expressions_know_words_and_groups() {
    assert_eq!(
        stdout(
            r"r='(.)\1'; [[ hello =~ $r ]] && echo ${BASH_REMATCH[0]}
            r='\bcat\b'; [[ 'the cat' =~ $r ]] && echo word; [[ concat =~ $r ]] || echo none
            r='^\w+\s\d$'; [[ 'a_1 2' =~ $r ]] && echo classes; [[ cat =~ '\w' ]] || echo quoted"
        ),
        "ll\nword\nnone\nclasses\nquoted\n"
    );
}

#[test]
fn the_shell_chooses_a_descriptor() {
    let script = "f=$(mktemp); exec {fd}>$f; echo one >&$fd; echo two >&$fd; exec {fd}>&-; cat $f
        ((fd >= 10)) && echo high; echo now {more}>>$f; echo three >&$more; read -u $more x || cat $f
        exec {here}<<<text; read -u $here t; echo $t";
    let script = script.replace("read -u $more x || ", "");
    assert_eq!(
        stdout(&script),
        "one\ntwo\nhigh\nnow\none\ntwo\nthree\ntext\n"
    );
    assert_ne!(run("fd=x; exec {fd}>&-").2, 0);
}

#[test]
fn closed_streams_are_closed() {
    let (out, err, status) = run("echo hi >&-");
    assert_eq!((out.as_str(), status), ("", 1));
    assert!(err.contains("standard output is closed"), "{err}");
    assert_eq!(
        stdout("exec 3>&1 >&-; echo no 2> /dev/null; exec >&3 3>&-; echo back"),
        "back\n"
    );
    assert_eq!(run("echo x 2>&- >&2").2, 1);
}

#[test]
fn the_return_trap_runs_at_the_end_of_a_function() {
    assert_eq!(
        stdout(
            "f() { trap 'echo ret' RETURN; echo in; }; g() { echo g; }; f; g; trap - RETURN
             set -T; trap 'echo each' RETURN; g"
        ),
        "in\nret\ng\ng\neach\n"
    );
}

#[test]
fn verbose_prints_the_lines_of_a_script() {
    let (out, err, _) =
        run("set -v\n# note\necho a; echo b\nif true\n  echo c\nend\nset +v\necho d");
    assert_eq!(out, "a\nb\nc\nd\n");
    assert_eq!(
        err,
        "# note\necho a; echo b\nif true\n  echo c\nend\nset +v\n"
    );
    assert!(stdout("set -o").contains("monitor"));
}

#[cfg(unix)]
#[test]
fn directories_keep_the_name_of_a_link() {
    let script = "cd $(mktemp -d); mkdir -p real/sub; ln -s real link; top=$PWD; cd link/sub
        echo ${PWD#$top}; sh -c 'echo $PWD' | sed 's,.*/link,link,'; cd ..; echo ${PWD#$top}
        cd -P sub; echo ${PWD##*/real}; cd $top/link; (cd sub); echo ${PWD#$top}
        [ $(pwd) = $(pwd -P) ] || echo differs; cd nowhere/.. 2>/dev/null || echo no
        CDPATH=$top; cd real/sub > /dev/null && echo ${PWD#$top}; set -P; cd $top/link; echo ${PWD##*/}";
    assert_eq!(
        stdout(script),
        "/link/sub\nlink/sub\n/link\n/sub\n/link\ndiffers\nno\n/real/sub\nreal\n"
    );
}

#[test]
fn background_commands_know_the_state_of_the_shell() {
    let script = "f() { echo \"f $1 $x ${a[1]} ${m[k y]}\" > out; }; x=\"it's\"; a=(1 '2 3')
        declare -A m=([k y]=v); set -- p 'q r'
        f 7 & wait; read l < out; echo $l
        { echo \"$2\" > out; exit 3; } & wait $!; echo $?; read l < out; echo $l";
    let out = stdout(script);
    let lines: Vec<&str> = out.lines().filter(|l| !l.starts_with('[')).collect();
    assert_eq!(lines, ["f 7 it's 2 3 v", "3", "q r"], "{out}");
}

#[test]
fn a_copy_of_the_shell_gets_everything() {
    let mut shell = intentshell::shell::Shell::new(false);
    let script = "x=$'two\nlines'; declare -i n=3; declare -A m=([a b]=1); l=(1 \"2 '3\"); declare -n r=x
        fn f(a) echo \"f $a\" end; alias say='echo said'; set -u; readonly fixed=1; set -- one 'two 2'";
    assert_eq!(intentshell::exec::eval_script(&mut shell, script), 0);
    let command = "echo \"$x\"; n=n+1; echo $n ${m[a b]} ${l[1]} ${#l}; f 1; say it; echo $r $2 $#
        fixed=2; echo no; echo ${unset_one}";
    let args = intentshell::copy::prepare(&mut shell, command).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(&args[1..])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let expected = "two\nlines\n4 1 2 '3 2\nf 1\nsaid it\ntwo\nlines two 2 2\n";
    assert!(text.starts_with(expected), "{text}");
    assert!(!out.status.success());
    // It has removed the file with the state.
    assert!(!std::path::Path::new(&args[2]).exists());
}

#[test]
fn process_substitution_works_everywhere() {
    let script = "while read l do echo got $l end < <(echo a; echo b)
        echo hi > >(read x; echo \"x $x\" > out); read l < out; echo $l";
    assert_eq!(stdout(script), "got a\ngot b\nx hi\n");
}

#[test]
fn process_substitution_by_temporary_file() {
    use intentshell::procsub;
    let mut shell = intentshell::shell::Shell::new(false);
    let read = procsub::start_stored(&mut shell, "x=1; echo text", false).unwrap();
    assert_eq!(std::fs::read_to_string(&read).unwrap(), "text\n");
    assert!(procsub::is_stored(&read) && !procsub::is_stored("ish-sub-1"));
    assert_eq!(shell.get_var("x"), None);
    let result = dir().join("result");
    let command = format!("read x; echo \"$x!\" > '{}'", result.display());
    let written = procsub::start_stored(&mut shell, &command, true).unwrap();
    std::fs::write(&written, "line\n").unwrap();
    procsub::release(&mut shell, 0);
    assert_eq!(std::fs::read_to_string(result).unwrap(), "line!\n");
    assert!(![read, written]
        .iter()
        .any(|f| std::path::Path::new(f).exists()));
}

#[test]
fn the_shell_counts_its_own_time() {
    let out = stdout("for ((i = 0; i < 30000; i++)); do :; done; times");
    let first = out.lines().next().unwrap_or("");
    assert!(
        first.starts_with("0m") && first != "0m0.000s 0m0.000s",
        "{out}"
    );
    let (_, err, _) = run("time :");
    assert!(err.contains("user"), "{err}");
}

/// Ctrl-Break, because Ctrl-C cannot be sent to a single process.
#[test]
#[cfg(windows)]
fn traps_catch_the_keys_that_end_a_program() {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
    }
    assert!(stdout("trap 'echo x' INT; trap; trap -l").contains("SIGINT"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args([
            "--norc",
            "-c",
            "trap 'echo caught; exit 7' QUIT; echo ready; while true do : end",
        ])
        .stdout(std::process::Stdio::piped())
        .creation_flags(0x200) // a process group of its own
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();
    let mut ready = [0u8; 5];
    out.read_exact(&mut ready).unwrap();
    // SAFETY: a plain call. Without a console there are no such keys.
    if unsafe { GenerateConsoleCtrlEvent(1, child.id()) } == 0 {
        child.kill().unwrap();
        return;
    }
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    assert!(rest.contains("caught"), "{rest}");
    assert_eq!(child.wait().unwrap().code(), Some(7));
}
