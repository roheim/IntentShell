//! `ish check`: mistakes are found, correct scripts pass, nothing runs.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use intentshell::check::{check_text, table_columns, Finding, Severity};
use intentshell::shell::Shell;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ish-check-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn check(text: &str) -> Vec<Finding> {
    check_text(&Shell::new(false), text, None, true)
}

fn ish(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(args)
        .current_dir(dir)
        .env("INTENTSHELL_HOME", dir.join("home"))
        .env("HOME", dir)
        .env("NO_COLOR", "1")
        .output()
        .unwrap()
}

/// Script, line and column of its only mistake, and part of the message.
const MISTAKES: &[(&str, usize, usize, &str)] = &[
    // Syntax, with the place where the block opens.
    (
        "echo a\nif true then\n  echo b\n",
        2,
        1,
        "'if' is never closed",
    ),
    ("for f in a b echo $f end", 1, 1, "'for' is never closed"),
    ("echo a\necho \"b\n", 2, 6, "unclosed double quote"),
    ("echo a ) ; echo b", 1, 8, "nothing after it runs"),
    ("echo hi\nend", 2, 1, "none is open"),
    (
        "echo \"$(if true then echo x)\"",
        1,
        9,
        "'if' is never closed",
    ),
    ("? find files\necho x", 1, 1, "read as one goal"),
    // Habits from other shells.
    ("cat <<EOF\nhi", 1, 5, "not closed"),
    ("fn f()\n  shopt -s x\nend", 2, 3, "'shopt' has no option x"),
    ("echo ${HOME@Z}", 1, 6, "unsupported expansion"),
    ("case x in x) echo", 1, 1, "never closed with 'esac'"),
    ("x = 5", 1, 1, "run as a command"),
    ("x= 5", 1, 1, "x set to nothing"),
    ("x=1; $x=5", 1, 6, "has no '$'"),
    ("#!/bin/bash\necho a", 1, 1, "for bash"),
    ("set -q", 1, 1, "no option -q"),
    ("read -z a", 1, 1, "no option -z"),
    ("printf '%a' 3", 1, 1, "'%a'"),
    ("echo $((2 ^^ 3))", 1, 9, "wrong arithmetic"),
    ("echo a 300> f", 1, 8, "from 0 to 99"),
    // What changed with the language additions.
    ("x=[a, b]", 1, 1, "commas"),
    ("json=[1,2,3]", 1, 1, "brackets are dropped"),
    ("HOST=[::1]", 1, 1, "brackets are dropped"),
    ("export x=[a b]", 1, 1, "cannot assign a list"),
    ("echo a 2>&1 > f", 1, 8, "errors do not go to the file"),
    (
        "for f in $(echo a b) do echo $f end",
        1,
        10,
        "loop runs once",
    ),
    (
        "x='a b'\nfor f in $x do echo $f end",
        2,
        10,
        "loop runs once",
    ),
    (
        "fn f(o) sh $o end; o='-a -b'; f $o; sh $o",
        1,
        12,
        "one argument",
    ),
    ("files | where siz > 1", 1, 9, "no column 'siz'"),
    ("files | where size like 1", 1, 9, "no operator 'like'"),
    ("procs | sort-by cpus", 1, 9, "no column 'cpus'"),
    (
        "match $HOME\n  * then echo a\n  /x then echo b\nend",
        3,
        3,
        "never reached",
    ),
    // Tests that are always true or always false.
    ("test $HOME=a", 1, 1, "always true"),
    ("x=1; if test $x > 3 then echo a end", 1, 9, "redirection"),
    ("[ ! -Q $HOME ]", 1, 1, "no -Q"),
    ("test -Q $HOME", 1, 1, "no -Q"),
    ("test a -lte b", 1, 1, "cannot compare"),
    ("test 1.5 -gt 1", 1, 1, "whole numbers"),
    ("[ a = b]", 1, 1, "needs a ']'"),
    ("[$HOME = a ]", 1, 1, "run as a command"),
    ("test -f a echo b", 1, 1, "too many words"),
    // Names and flow.
    ("name=1; echo $naem", 1, 14, "$naem is never set"),
    ("name=1; echo $((naem + 1))", 1, 17, "$naem is never set"),
    ("ehco hi", 1, 1, "command not found"),
    ("fff; fn fff() echo a end", 1, 1, "before it is defined"),
    ("fn f(a) echo $a end; f x y", 1, 22, "takes 1 argument"),
    ("n=0; fn f() n=$((n+1)) end; f; echo $n", 1, 13, "is lost"),
    ("exit 1\necho a", 2, 1, "never runs"),
    ("x= (a b)", 1, 4, "a blank between"),
    ("break", 1, 1, "outside a loop"),
    ("fn f() return no end", 1, 8, "takes a number"),
    ("if true end", 1, 1, "nothing to run"),
];

#[test]
#[cfg(unix)]
fn mistakes_are_found_where_they_are() {
    for (script, line, column, message) in MISTAKES {
        let found = check(script);
        let hit = found
            .iter()
            .find(|f| f.message.contains(message))
            .unwrap_or_else(|| panic!("{script:?}: no '{message}' in {found:#?}"));
        assert_eq!((hit.line, hit.column), (*line, *column), "{script:?}");
    }
}

#[test]
#[cfg(unix)]
fn correct_scripts_pass() {
    let scripts = [
        "",
        "# only a comment",
        "x=[a b]; for f in $x do echo $f end",
        "x=[]; x=[$x a]; echo ${#x} ${x[0]}",
        "lines=[$(ls)]; for l in $lines do echo $l end",
        "for a in \"$@\" do echo $a end",
        "for f in *.txt do echo ${f%.txt} end",
        "x=$(ls 2>&1 > /dev/null)",
        "ls 2>&1 > /dev/null | cat",
        "ls > /dev/null 2>&1",
        "echo a >&2",
        "test -f a 2> /dev/null || echo b",
        "test -r a -a -w a -o a -nt b && ! test -f a && test ! a = b && test ! -f a && [ ! -d $HOME ]",
        "if test a = b || test -n \"$1\" then echo c end",
        "while read line do echo $line end < /etc/hosts",
        "while true do break end",
        "set -o sh; a='x y'; for i in $a; do echo $i; done; for i in $(echo a b); do echo $i; done",
        "set -o sh\nn=0; f() { n=$((n+1)); }; f; echo $n; o='-a -b'; sh $o; if [ $o ]; then echo a; fi",
        "echo a | sort &\n{ echo a; echo b; } & wait",
        "read -rsn1 -t 2 -p 'key: ' key; read -ra p; read -d '' -u 3 all; echo $key $p $all",
        "function f { echo a; }; f; function g() { echo b; }; g; for x in a b; { echo $x; }",
        "coproc P { cat; }; echo a >&\"${P[1]}\"; read x <&${P[0]}; echo $x $P_PID; exec {P[1]}>&-",
        "f() { COMPREPLY=($(compgen -W \"a b\" -- \"${COMP_WORDS[COMP_CWORD]}\")); }; complete -F f x; compopt -o nospace x",
        "set -bH -o vi; bind -x '\"\\C-t\": echo $READLINE_LINE'; bind 'set editing-mode vi'; set +H",
        "f() { caller 0; echo ${FUNCNAME[1]} $BASH_SOURCE; }; f; enable -n echo; set -kB +h; fc -l",
        "shopt -s nullglob extglob; shopt -qo errexit; x=ab; rm -f !(a|b) @(c|d).o",
        "x=ab; case $x in\n!(a|b)) echo ${x##+(a)} ${x@A} ${x@a} ${x@E};;\nesac; [[ $x == @(a|b) ]]",
        "[ -t 0 ] && [ -o errexit ] || test a '<' b; [ -a /x ]; printf '%q %g %(%Y)T' a 1.5 -1",
        "echo $((16#ff + 2#101)); exec -a name sh -c true",
        "fn f(a, b) echo $a $b $3 end; f 1 2 3",
        "fn f() g end; fn g() echo a end; f",
        "fn f() x=1; g end; fn g() echo $x end; f",
        "fn f() export RESULT=1 end; f; echo $RESULT",
        "fn f() i=1; echo $i end; i=2; f; echo $i",
        "echo ${maybe:-default} $maybe",
        "echo $SOME_SETTING",
        "if test -z \"$maybe\" then echo unset end",
        "alias hey='echo hi'; hey you",
        "select x in a b; do echo $x $REPLY; break; done",
        "declare -i n=3; let 'm = n + 1'; ls | mapfile -t rows; echo $n $m ${#rows}",
        "exec 3> log; echo a >&3; exec 3>&-; read -u 4 x 4< log; echo $x >| log",
        "a=(x 'y z'); a[1]=q; a+=(w); for i in \"${a[@]}\" do echo \"$i\" end; echo ${#a[@]} ${!a[@]}",
        "declare -A m=([one]=1); m[two words]=2; k=one; echo ${m[$k]} \"${m[two words]}\"; ((m[one]++))",
        "fn f(name) local -n r=$name; r=(1 2) end; f x; echo ${x[0]}",
        "exec {log}> f; echo x >&$log; echo ${log-none} ${!lo*}; set -vmP; trap 'echo x' RETURN",
        "set -aE; set -o allexport; set -o",
        "for ((i = 0; i < 3; i++)) do ((i == 1)) && echo $i $LINENO end",
        "x=v1; [[ $x =~ ^v([0-9])$ ]] && echo ${BASH_REMATCH[1]} $((x > 1.5))",
        "n=HOME; echo ${!n} ${n@Q} ${n^^[a-z]} ~+; test -v n && [ ! -v n ]",
        "type nosuchtool && nosuchtool --version",
        "if test -d /opt/homebrew then nosuchtool update end",
        "./nosuchscript",
        "files | where size > 1mb and name contains a | sort-by modified -r",
        "files --json | sort-by name",
        "echo '`a` {a,b}' \"{a,b}\" \\`x\\`",
        "cat <<EOF\nhi\nEOF\nx=`date`; echo $x {a,b} $((2 ** 3))",
        "i=0; until test $((i++)) -ge 3; do echo ${i:?}; end",
        "sh -c 'x=1; [[ a ]]; local y'",
        "IFS= read line",
        "i=0; ((i++)); for ((j=0; j<2; j++)) do echo $j $i; done",
        "x=ab; if [[ $x =~ ^(a|c)b$ ]] then echo ${BASH_REMATCH[1]}; fi",
        "f() { echo $1; }; f a",
        "case $1 in a|b) echo y ;; *) echo n ;; esac",
        "x=1; if [[ -n $x && $x == 1 ]]; then echo $x; fi",
        "y+=a; echo $y; l=[a]; l+=[b]; for i in $l do echo $i end; export PATH+=:/x; : done",
        "read -r a b <<< 'p q'; echo $a $b",
        "read -a l <<< p; echo ${l[0]}",
        "printf -v x %d 1; echo $x",
        "try false catch echo $? end",
        "match $1\n  a, b then echo 1\n  * then echo 2\nend",
        "echo $((x = = 1)) # check: ignore",
        "# check: ignore\nbreak",
        "? find big files",
        "sleep 1 &",
        "echo é; x=1; echo \"✦ $x\"",
        "printf '%s 100%\\n' a",
    ];
    for s in scripts {
        assert_eq!(check(s), [], "{s:?}");
    }
}

#[test]
#[cfg(unix)]
fn bundled_scripts_pass() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("tests/features.ish")];
    for e in fs::read_dir(root.join("modules")).unwrap().flatten() {
        files.push(e.path().join("module.ish"));
    }
    files.retain(|f| f.is_file());
    assert!(files.len() > 3);
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        let found = check_text(&Shell::new(false), &text, Some(&f), true);
        assert_eq!(found, [], "{}", f.display());
    }
}

#[test]
fn nothing_in_the_script_runs() {
    let dir = temp_dir("norun");
    let script = "echo a > made1\nx=$(echo b > made2)\necho $(( $(echo 1 > made3) + 1 ))\n\
                  fn f() echo c > made4 end\nf\nsource ./lib.ish\nmodule load ./mod.ish\n";
    fs::write(dir.join("s.ish"), script).unwrap();
    fs::write(dir.join("lib.ish"), "echo a > made5\n").unwrap();
    fs::write(dir.join("mod.ish"), "echo a > made6\n").unwrap();
    let out = ish(&dir, &["check", "s.ish"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    for n in 1..=6 {
        assert!(!dir.join(format!("made{n}")).exists(), "made{n}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[cfg(unix)]
fn names_from_other_files_are_known() {
    let dir = temp_dir("names");
    fs::create_dir_all(dir.join("home")).unwrap();
    fs::write(dir.join("lib.ish"), "fn from_lib() echo a end\nlibvar=1\n").unwrap();
    fs::write(
        dir.join("home/config.intentshell"),
        "alias from_rc='echo b'\n",
    )
    .unwrap();
    let script =
        "here=$(dirname \"$0\")\nsource \"$here/lib.ish\"\nfrom_lib\necho $libvar\nfrom_rc\n";
    fs::write(dir.join("s.ish"), script).unwrap();
    let out = ish(&dir, &["check", "s.ish"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    // Without the startup files, the alias is unknown.
    let out = ish(&dir, &["--norc", "check", "s.ish"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("s.ish:5:1: warning"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn command_line_output_and_status() {
    let dir = temp_dir("cli");
    fs::write(dir.join("good.ish"), "echo a\n").unwrap();
    fs::write(dir.join("bad.ish"), "echo a\n  break\n").unwrap();
    let out = ish(&dir, &["check", "good.ish", "bad.ish"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("good.ish: no mistakes found"), "{text}");
    assert!(text.contains("bad.ish:2:3: warning: 'break'"), "{text}");
    assert!(text.contains("bad.ish: 0 errors, 1 warning"), "{text}");

    let out = ish(&dir, &["check", "--json", "good.ish", "bad.ish"]);
    let rows: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["file"], "bad.ish");
    assert_eq!(rows[0]["line"], 2);
    assert_eq!(rows[0]["severity"], "warning");

    assert_eq!(ish(&dir, &["check"]).status.code(), Some(2));
    assert_eq!(ish(&dir, &["check", "missing.ish"]).status.code(), Some(2));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn errors_and_warnings_are_told_apart() {
    assert_eq!(check("x = 5")[0].severity, Severity::Error);
    assert_eq!(check("break")[0].severity, Severity::Warning);
}

/// `ish check` knows the columns of the builtin tables; keep them in step.
#[test]
fn table_columns_match_the_builtins() {
    let dir = temp_dir("tables");
    fs::write(dir.join("f"), "x").unwrap();
    for cmd in [
        "files",
        "procs",
        "disk",
        "env",
        "rc",
        "history",
        "tx",
        "snap list",
    ] {
        let mut words = cmd.split(' ');
        let name = words.next().unwrap();
        let args: Vec<Option<String>> = words.map(|w| Some(w.to_string())).collect();
        let known = table_columns(name, &args).unwrap();
        // The error message lists the real columns.
        let out = ish(&dir, &["-c", &format!("{cmd} | sort-by nosuchcolumn")]);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            err.contains(&format!("(columns: {})", known.join(", "))),
            "{cmd}: {err}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}
