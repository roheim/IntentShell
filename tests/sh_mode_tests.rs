//! `set -o sh` and `ish --sh`: the rules of `sh` where `ish` has its own.
use std::path::Path;
use std::process::Command;

fn run(args: &[&str], script: &str) -> String {
    let home = std::env::temp_dir().join(format!("ish_sh_mode_{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["--norc"])
        .args(args)
        .args(["-c", script])
        .current_dir(&home)
        .env("INTENTSHELL_HOME", home.join("state"))
        .env_remove("IFS")
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .replace("\r\n", "\n")
}

/// Prints how many arguments it gets, and each of them.
const SHOW: &str = "show() { printf '%s:' $#; for i do printf '<%s>' \"$i\"; done; echo; }\n";

/// Each script prints the text next to it under `--sh`, as `bash` does.
const AS_SH: &[(&str, &str)] = &[
    // Splitting at blanks, and joining to the text around.
    ("x='a  b '; show $x; show \"$x\"; show p$x-q; show $x\"q\"", "2:<a><b>\n1:<a  b >\n3:<pa><b><-q>\n3:<a><b><q>\n"),
    ("e=; show $e; show \"$e\"; show $e$e; show a $e b", "0:\n1:<>\n0:\n2:<a><b>\n"),
    ("show $(printf '1 2\\n3\\n'); show \"$(echo 1 2)\"; show $((1+2))", "3:<1><2><3>\n1:<1 2>\n1:<3>\n"),
    // Splitting at the characters of IFS.
    ("IFS=:; p=':a::b:'; show $p; p='a : b'; show $p", "4:<><a><><b>\n2:<a >< b>\n"),
    ("IFS=; x='a b'; show $x; unset IFS; show $x", "1:<a b>\n2:<a><b>\n"),
    ("old=$IFS; IFS=,; x='a,b c'; show $x; IFS=$old; show $x", "2:<a><b c>\n2:<a,b><c>\n"),
    ("args='-n -e'; echo $args hi", "hi"),
    // Operands.
    ("show ${9:-\"x y\" z}; x='a b'; show ${9:-$x}; show \"${9:-$x}\"", "2:<x y><z>\n2:<a><b>\n1:<a b>\n"),
    ("set -- 'a b' c; show ${1+\"$@\"}; show $@; show \"$@\"; show $*", "2:<a b><c>\n3:<a><b><c>\n2:<a b><c>\n3:<a><b><c>\n"),
    // Not in an assignment, a declaration, a `case` or a redirection.
    ("x='a  b'; y=$x; show \"$y\"; f() { local z=$x; show \"$z\"; }; f; case $x in 'a  b') echo same;; esac", "1:<a  b>\n1:<a  b>\nsame\n"),
    // Patterns that come from variables.
    ("g='*.txt'; case b.txt in $g) echo m;; esac; case b.txt in \"$g\") echo bad;; *) echo q;; esac", "m\nq\n"),
    ("g='b*'; [[ b.txt == $g ]] && echo m; [[ b.txt == \"$g\" ]] || echo q; v=a.b.c; s='.*'; echo ${v%$s} ${v%%$s}", "m\nq\na.b a\n"),
    ("p=[abc]; echo \"$p\"; case b in $p) echo in;; esac; a=(x); echo $a", "[abc]\nin\nx\n"),
    ("mkdir -p globs; cd globs; echo > a.log; echo > b.log; g='*.log'; echo $g; echo \"$g\"; set -f; echo $g", "a.log b.log\n*.log\n*.log\n"),
    ("q=[[:digit:]]*; case 4x in $q) echo d;; esac; case x4 in $q) echo d;; *) echo no;; esac", "d\nno\n"),
    // Variables of functions.
    ("f() { g=1; local l=2; h; echo $l; }; h() { l=5; }; l=out; f; echo $g $l", "5\n1 out\n"),
    ("r() { [ $1 -le 0 ] && return; local k=$1; r $((k-1)); echo $k; }; r 2", "1\n2\n"),
    ("t() { echo $V; }; V=1; V=9 t; echo $V; u() { unset V; }; u; echo ${V-unset}", "9\n1\nunset\n"),
    // Lists.
    ("a=(x y z); echo $a ${#a[@]} ${a[@]}; b=$a; echo ${#b[@]}; a=($(echo 1 2)); echo ${#a[@]}", "x 3 x y z\n1\n2\n"),
    // `read` takes a backslash as a quote.
    ("read a b <<'X'\none\\ two three\\\n four\nX\necho \"$a|$b\"; read -r a <<'X'\na\\b\nX\necho \"$a\"", "one two|three four\na\\b\n"),
];

#[test]
fn sh_mode_follows_sh() {
    for (script, expected) in AS_SH {
        assert_eq!(
            run(&["--sh"], &format!("{SHOW}{script}")),
            *expected,
            "{script}"
        );
    }
}

#[test]
fn the_option_can_be_turned_on_and_off() {
    let script = format!(
        "{SHOW}x='a b'; show $x\nset -o sh; show $x; set -o | grep -c '^sh .*on'; set +o sh; show $x"
    );
    // `show` was defined with the rules of ish, but its caller splits.
    if cfg!(unix) {
        assert_eq!(run(&[], &script), "1:<a b>\n2:<a><b>\n1\n1:<a b>\n");
    }
}

#[test]
fn functions_keep_the_rules_they_were_written_for() {
    let script = "x='a b'\nfn mine() for i in $x do echo \"[$i]\" end; y=1 end\nset -o sh\nmine; echo \"${y-unset}\"\n\
                  theirs() { for i in $x; do echo \"($i)\"; done; y=2; }\nset +o sh\ntheirs; echo $y";
    assert_eq!(run(&[], script), "[a b]\nunset\n(a)\n(b)\n2\n");
}

#[test]
fn copies_of_the_shell_keep_the_mode() {
    let script = "x='a b'; (printf '[%s]' $x); echo $(printf '[%s]' $x); { printf '[%s]' $x > job; } & wait; read r < job; echo \"$r\"";
    let out = run(&["--sh"], script);
    assert!(
        out.starts_with("[a][b][a][b]\n") && out.ends_with("[a][b]\n"),
        "{out}"
    );
}

#[test]
fn modules_and_hooks_keep_the_rules_of_ish() {
    let dir = std::env::temp_dir().join(format!("ish_sh_mode_mod_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("words.ish"),
        "V='a b'\nfn words() for i in $V do echo \"[$i]\" end end\nfor i in $V do echo \"{$i}\" end\n",
    )
    .unwrap();
    let path = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let script = format!("module load '{}'; words", path(&dir.join("words.ish")));
    let out = run(&["--sh"], &script);
    assert!(out.contains("{a b}") && out.contains("[a b]"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
