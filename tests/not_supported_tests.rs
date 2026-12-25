//! What the limitations page once listed as not supported.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A directory of its own for one test, used as state and working directory.
fn dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "ish-more-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Run `script` in `d` with `input` on standard input.
fn run_with(d: &Path, script: &str, input: &str) -> (String, String, i32) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["--norc", "-c", script])
        .current_dir(d)
        .env("INTENTSHELL_HOME", d.join("home"))
        .env("INTENTSHELL_AUTO_INTENT", "0")
        .env("NO_COLOR", "1")
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ish runs");
    // A script that does not read may have ended already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

fn stdout(script: &str) -> String {
    run_with(&dir(), script, "").0
}

fn typed(script: &str, input: &str) -> String {
    run_with(&dir(), script, input).0
}

#[test]
fn read_counts_characters_and_stops_at_delimiters() {
    let parts = "read -n 2 x; read -n1 y; read z; echo \"$x|$y|$z\"";
    assert_eq!(typed(parts, "abcdef\n"), "ab|c|def\n");
    // -n ends at a line end, -N does not.
    assert_eq!(typed("read -n 9 x; echo \"$? $x\"", "abc\nd"), "0 abc\n");
    assert_eq!(typed("read -N 5 x; echo \"$? $x\"", "abc\nd"), "0 abc\nd\n");
    assert_eq!(typed("read -N 9 x; echo \"$? $x\"", "abc"), "1 abc\n");
    assert_eq!(typed("read -n 2 x; echo $x", "é漢b"), "é漢\n");
    assert_eq!(typed("read -d : x; read y; echo $x $y", "a:b\n"), "a b\n");
    assert_eq!(
        typed("read -d '' x; echo \"$? $x\"; read y; echo $y", "a\nb\0c\n"),
        "0 a\nb\nc\n"
    );
    assert_eq!(typed("read -n 0 x; echo \"$? [$x]\"", "a"), "0 []\n");
}

#[test]
fn read_options_can_be_written_together() {
    assert_eq!(
        typed("read -ra p; echo ${#p[@]} ${p[1]}", "a b c\n"),
        "3 b\n"
    );
    assert_eq!(typed("IFS=: read -rsa p; echo ${p[1]}", "a:b\n"), "b\n");
    assert_eq!(typed("read -rsn1 -p '' key; echo $key", "yes\n"), "y\n");
    // Without a terminal -e and -i change nothing.
    assert_eq!(typed("read -e -i text x; echo $x", "b\n"), "b\n");
    let (_, err, status) = run_with(&dir(), "read -z x", "a\n");
    assert!(err.contains("-z"), "{err}");
    assert_eq!(status, 2);
}

#[test]
fn read_gives_up_after_its_time() {
    // The pipe stays open, as nothing is written into it.
    let mut child = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["--norc", "-c", "read -t 0.2 x; echo \"$? [$x]\""])
        .env("INTENTSHELL_HOME", dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut open = child.stdin.take().unwrap();
    open.write_all(b"ab").unwrap();
    open.flush().unwrap();
    let out = child.wait_with_output().unwrap();
    drop(open);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "142 [ab]");
    assert_eq!(typed("read -t 5 x; echo $? $x", "abc\n"), "0 abc\n");
}

#[test]
fn function_with_and_without_parentheses() {
    let script = "function a { echo \"a $1\"; }
function b() { echo b; }
function c ()
{
  echo c
}
function my-d ( x=1; echo d )
a 1; b; c; my-d; echo [$x]";
    assert_eq!(stdout(script), "a 1\nb\nc\nd\n[]\n");
    assert!(intentshell::lexer::needs_continuation("function a {"));
    assert!(intentshell::lexer::needs_continuation("function a"));
    assert!(!intentshell::lexer::needs_continuation(
        "function a { echo x; }"
    ));
}

#[test]
fn for_takes_a_body_in_braces() {
    assert_eq!(stdout("for x in a b; { echo $x; }; echo z"), "a\nb\nz\n");
    assert_eq!(stdout("for ((i = 0; i < 2; i++)) { echo $i; }"), "0\n1\n");
    assert_eq!(stdout("for x in a b; {\n  echo $x\n}\necho z"), "a\nb\nz\n");
    assert_eq!(stdout("for ((i = 0; i < 2; i++)); { echo $i; }"), "0\n1\n");
    // A group of commands in an ordinary loop stays one.
    assert_eq!(stdout("for x in a b; do { echo $x; }; done"), "a\nb\n");
    assert_eq!(
        stdout("for x in a b\n{ echo $x; }\necho -\nend"),
        "a\n-\nb\n-\n"
    );
    assert!(intentshell::lexer::needs_continuation("for x in a b; {"));
    assert!(!intentshell::lexer::needs_continuation(
        "for x in a b; { echo $x; }"
    ));
}

#[test]
fn numbers_in_other_bases() {
    assert_eq!(
        stdout("x=08; y=ff; echo $((16#ff)) $((2#1010 + 1)) $((36#Zz)) $((10#$x)) $((16#$y))"),
        "255 11 1295 8 255\n"
    );
    assert_ne!(run_with(&dir(), "echo $((2#12))", "").2, 0);
}

#[test]
fn printf_quotes_shortens_and_prints_times() {
    // A backslash is part of a path on Windows, so quotes are used there.
    let quoted = match cfg!(windows) {
        true => "'a b'|''|'it'\\''s'|'$x*'|",
        false => "a\\ b|''|it\\'s|\\$x\\*|",
    };
    assert_eq!(stdout("printf '%q|' 'a b' '' \"it's\" '$x*'"), quoted);
    assert_eq!(
        stdout("printf '%g %g %g %G' 1.5 1000000 0.0001 0.00001"),
        "1.5 1e+06 0.0001 1E-05"
    );
    assert_eq!(
        stdout("printf '%(%Y-%m-%d %H:%M)T|%6(%Y)T' 86460 0"),
        "1970-01-02 00:01|  1970"
    );
    assert_eq!(stdout("printf '%(%Y)T' -1").len(), 4);
}

#[test]
fn more_tests() {
    assert_eq!(
        stdout(
            "[ -t 0 ] || echo pipe
[ -o errexit ] || echo off; set -e; [[ -o errexit ]] && echo on; set +e
test a '<' b && echo lt; [ b \\> a ] && echo gt
x=-t; [ $x ] && echo word"
        ),
        "pipe\noff\non\nlt\ngt\nword\n"
    );
    let d = dir();
    std::fs::write(d.join("f"), "x").unwrap();
    assert_eq!(
        run_with(&d, "[ -a f ] && [[ -a f ]] && echo a", "").0,
        "a\n"
    );
}

#[test]
#[cfg(unix)]
fn owners_modes_and_devices() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir();
    std::fs::write(d.join("f"), "x").unwrap();
    std::fs::set_permissions(d.join("f"), std::fs::Permissions::from_mode(0o4755)).unwrap();
    let script = "[ -O f ] && echo mine; [ -u f ] && echo u; [ -g f ] || echo no-g
[ -k f ] || echo no-k; [ -c /dev/null ] && echo c; [ -b /dev/null ] || echo no-b
[ -N f ] && echo new";
    assert_eq!(
        run_with(&d, script, "").0,
        "mine\nu\nno-g\nno-k\nc\nno-b\nnew\n"
    );
}

#[test]
#[cfg(unix)]
fn umask_takes_letters() {
    assert_eq!(
        stdout(
            "umask 022; umask -S; umask u=rwx,g=rx,o=; umask; umask g-x; umask -p
umask a+rwx; umask"
        ),
        "u=rwx,g=rx,o=rx\n0027\numask 0037\n0000\n"
    );
    assert_ne!(run_with(&dir(), "umask u=q", "").2, 0);
}

#[test]
#[cfg(unix)]
fn exec_and_command_options() {
    assert_eq!(stdout("exec -a other sh -c 'echo $0'"), "other\n");
    assert_eq!(stdout("exec -l sh -c 'echo $0'"), "-sh\n");
    assert_eq!(
        stdout("export FOO=1; exec -c /bin/sh -c 'echo [$FOO]'"),
        "[]\n"
    );
    assert_eq!(
        stdout("PATH=/none; command -p sh -c 'echo found'"),
        "found\n"
    );
}

#[test]
fn the_command_inside_is_rated() {
    use intentshell::risk::{assess_command, RiskLevel};
    for line in [
        "exec -a name rm -rf dist",
        "exec -cl rm -rf dist",
        "command -p rm -rf dist",
        "function f { rm -rf dist; }",
        "function f() { rm -rf dist; }",
        "for x in a b; { rm -rf dist; }",
        "!(rm -rf dist; ls)",
    ] {
        assert_eq!(assess_command(line).level, RiskLevel::Dangerous, "{line}");
    }
    assert_eq!(assess_command("command -v rm").level, RiskLevel::Safe);
}

#[test]
fn groups_of_patterns_in_tests_and_expansions() {
    let script = "x=aaabbb
[[ ab == @(ab|cd) && abab == +(ab) && x == *(ab)x && ab == ?(ab) ]] && echo 1
[[ ab == !(ab|cd) ]] || echo 2
[[ foobar == foo!(baz) ]] && echo 3
[[ 'a|b' == @(a\\|b|c) && 'a b' == @(a b|c) ]] && echo 4
case $x in
  !(aaabbb|c)) echo no;;
  +([ab])) echo 5;;
esac
echo ${x##+(a)} ${x%%+(b)} ${x//@(a|b)/-} ${x/+(a)/-}
p='@(ab|cd)'; [[ ab == $p ]] || echo text";
    assert_eq!(stdout(script), "1\n2\n3\n4\n5\nbbb aaa ------ -bbb\ntext\n");
    // Quoted, it is a text.
    assert_eq!(stdout("echo '@(a|b)' @(a|b)"), "@(a|b) @(a|b)\n");
}

#[test]
fn an_exclamation_mark_before_a_subshell_negates_it() {
    let script = "!(false) && echo 1; if !(true); then echo no; fi; [[ !(a == b) ]] && echo 2";
    assert_eq!(stdout(script), "1\n2\n");
}

#[test]
fn groups_of_patterns_match_files() {
    let d = dir();
    std::fs::create_dir_all(d.join("sub/deep")).unwrap();
    for f in ["a.c", "b.h", "c.o", ".d", "sub/x", "sub/deep/x"] {
        std::fs::write(d.join(f), "").unwrap();
    }
    let script = "echo !(*.o|sub|home); echo @(a|b).*; echo +([a-c]).[ch]; echo @(.d|a.c)
echo sub/?(deep)/x sub/+(x|y); echo sub/**; rm !(a.c|sub|home); echo *.*";
    assert_eq!(
        run_with(&d, script, "").0.replace('\\', "/"),
        "a.c b.h\na.c b.h\na.c b.h\n.d a.c\nsub/deep/x sub/x\nsub/ sub/deep sub/deep/x sub/x\na.c\n"
    );
}

#[test]
fn shopt_changes_how_patterns_work() {
    let d = dir();
    std::fs::write(d.join(".a"), "").unwrap();
    std::fs::write(d.join("b1"), "").unwrap();
    let run = |script: &str| run_with(&d, script, "").0;
    assert_eq!(run("shopt -s nullglob; echo x *.zz y '*.zz'"), "x y *.zz\n");
    assert_eq!(
        run("shopt -s dotglob; echo ?[a1]; shopt -u dotglob; echo ?[a1]"),
        ".a b1\nb1\n"
    );
    assert_eq!(run("shopt -s nocaseglob; echo B*"), "b1\n");
    assert_eq!(run("shopt -s failglob\necho *.zz\necho $?"), "1\n");
    let script = "shopt -s nocasematch; x=AbA; echo ${x//a/-}
[[ ABC == a*c && FOO =~ ^f(o+)$ ]] && echo ${BASH_REMATCH[1]}
case Q in q) echo q;; esac; [ A = a ] || echo test";
    assert_eq!(run(script), "-b-\nOO\nq\ntest\n");
}

#[test]
fn shopt_shows_and_checks_options() {
    assert_eq!(
        stdout("shopt -q nullglob || echo off; shopt -s nullglob; (shopt -u nullglob; shopt -p nullglob); shopt nullglob"),
        "off\nshopt -u nullglob\nnullglob       \ton\n"
    );
    assert_eq!(
        stdout("shopt -so errexit; shopt -po errexit; false; echo no"),
        "set -o errexit\n"
    );
    let (_, err, status) = run_with(&dir(), "shopt -s nope", "");
    assert!(err.contains("nope") && status == 1, "{err}");
    // Setting what always holds is fine, the opposite is not.
    assert_eq!(
        run_with(&dir(), "shopt -s checkwinsize histappend", "").2,
        0
    );
    assert_eq!(run_with(&dir(), "shopt -s cdspell", "").2, 1);
}

#[test]
fn shopt_changes_other_commands() {
    assert_eq!(
        stdout("shopt -s xpg_echo; echo 'a\\tb'; echo -E 'a\\tb'"),
        "a\tb\na\\tb\n"
    );
    assert_eq!(
        stdout("shopt -s execfail; exec ./missing; echo $?"),
        "127\n"
    );
    assert_eq!(
        stdout("set -e; x=$(false; echo a); echo $x; shopt -s inherit_errexit; x=$(false; echo a) || true; echo $x; x=$(false; echo a); echo no"),
        "a\na\n"
    );
}

#[test]
fn source_looks_in_path_and_takes_arguments() {
    let d = dir();
    std::fs::create_dir_all(d.join("lib")).unwrap();
    std::fs::write(d.join("lib/tool"), "echo \"tool $# $1\"\n").unwrap();
    std::fs::write(d.join("here"), "echo \"here $1\"\n").unwrap();
    let script =
        "PATH=lib; set -- z; . tool a b; source here; echo $1; shopt -u sourcepath; . tool";
    let (out, err, status) = run_with(&d, script, "");
    assert_eq!(out, "tool 2 a\nhere z\nz\n");
    assert!(err.contains("tool") && status == 1, "{err}");
}

#[test]
fn a_variable_can_describe_itself() {
    let script = "x=\"it's\"; echo \"${x@A}\"; declare -ir n=3; echo \"${n@A} ${n@a}\"
l=(1 'b c'); echo \"${l[@]@A}\"; printf '<%s>' \"${l[@]@k}\"; echo; echo \"${l[@]@K}\"
e='a\\tb'; echo \"${e@E}\"; echo \"[${none@A}${none@a}]\"; set -- a 'b c'; echo \"${@@A}\"";
    assert_eq!(
        stdout(script),
        "x='it'\\''s'\ndeclare -ir n='3' ir\ndeclare -a l=('1' 'b c')\n<0><1><1><b c>\n0 '1' 1 'b c'\na\tb\n[]\nset -- 'a' 'b c'\n"
    );
}
