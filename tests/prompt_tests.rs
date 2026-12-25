//! What belongs to the prompt: `complete`, `bind`, the keys of `vi`, history
//! expansion and `set -b`.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A directory of its own for one test, used as state and working directory.
fn dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "ish-prompt-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("home")).unwrap();
    d
}

fn run(script: &str) -> (String, String) {
    let d = dir();
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["--norc", "-c", script])
        .current_dir(&d)
        .env("INTENTSHELL_HOME", d.join("home"))
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    (text(&out.stdout), text(&out.stderr))
}

fn stdout(script: &str) -> String {
    run(script).0
}

#[test]
fn compgen_prints_what_fits() {
    assert_eq!(
        stdout("compgen -W 'apple banana avocado' -- a; compgen -W x y; echo $?"),
        "apple\navocado\n1\n"
    );
    // The words may hold variables, commands and quotes.
    assert_eq!(
        stdout("x='one two'; compgen -W '$x $(echo out) \"a b\" c;d'"),
        "one\ntwo\nout\na b\nc;d\n"
    );
    assert_eq!(
        stdout("compgen -W 'aa ab ac' -X ab a; compgen -W 'aa ab ac' -X '!&b' a"),
        "aa\nac\nab\n"
    );
    assert_eq!(stdout("compgen -W 'a b' -P '<' -S '>'"), "<a>\n<b>\n");
    let files = "touch f1 f2; mkdir fd; compgen -f f; compgen -d f; compgen -G 'f[12]'";
    assert_eq!(stdout(files), "f1\nf2\nfd\nfd\nf1\nf2\n");
    let names = "foo() { :; }; compgen -A function fo; compgen -b compg; compgen -k unt
abc=1; compgen -v abc; compgen -A signal SIGTER; compgen -A shopt nullg; compgen -A setopt his";
    assert_eq!(
        stdout(names),
        "foo\ncompgen\nuntil\nabc\nSIGTERM\nnullglob\nhistexpand\nhistory\n"
    );
    // The result of a function, also of one that `sh` would not have.
    assert_eq!(
        stdout("fn f(cmd, word)\nCOMPREPLY=[x \"y $word\"]\nend\ncompgen -F f w"),
        "x\ny w\n"
    );
    let lines = "f() { COMPREPLY=($(compgen -W 'web1 web2 db' -- \"$2\")); }; compgen -F f -S . we";
    assert_eq!(stdout(lines), "web1.\nweb2.\n");
}

#[test]
fn complete_keeps_rules() {
    let script = "complete -W 'a b' foo; complete -o nospace -F f bar; complete -p
complete -r foo; complete -p foo; echo $?
compopt +o nospace -o default bar; complete -p bar
(complete -r); complete -p bar; complete -D -df; complete -p -D";
    let (out, err) = run(script);
    assert_eq!(
        out,
        "complete -o nospace -F f bar\ncomplete -W 'a b' foo\n1\n\
         complete -o default -F f bar\ncomplete -o default -F f bar\ncomplete -d -f -D\n"
    );
    assert!(err.contains("foo: no completion is set"), "{err}");
    assert_eq!(
        stdout("complete -o no x; complete -A no x; complete -W; compopt -o nospace; echo $?"),
        "1\n"
    );
}

#[test]
fn bind_lists_and_changes_keys() {
    let script = r#"bind -p | grep '"\\C-a"'; bind -q yank
bind '"\C-a": kill-line' 'Control-t: "echo hi\C-m"'; bind -x '"\ez": echo z'
bind -q kill-line; bind -s; bind -X; bind -r '\C-a'; bind -q kill-line
(bind -u yank); bind -q yank; bind -u yank; bind -q yank; echo $?
bind 'set completion-ignore-case on'; bind 'set editing-mode vi'; bind -v
bind nonsense; bind '"a": nonsense'; bind 'set nonsense 1'; echo $?"#;
    // Not every system has a `grep` that agrees about the backslashes.
    let script = script.replace("bind -p | grep '\"\\\\C-a\"'; ", "");
    assert_eq!(
        stdout(&script),
        r#"yank can be invoked via "\C-y".
kill-line can be invoked via "\C-a", "\C-k".
"\C-t": "echo hi\C-m"
"\ez": "echo z"
kill-line can be invoked via "\C-k".
yank can be invoked via "\C-y".
yank is not bound to any keys.
1
set bell-style none
set completion-ignore-case on
set editing-mode vi
set show-all-if-ambiguous off
1
"#
    );
    let file = "printf '%s\\n' '# mine' '$if Bash' '\"\\C-t\": yank' '$else' '\"\\C-o\": yank' '$endif' 'set unknown x' > rc
bind -f rc; bind -q yank";
    let (out, err) = run(file);
    assert_eq!(out, "yank can be invoked via \"\\C-t\", \"\\C-y\".\n");
    assert!(err.contains("left out 1 lines"), "{err}");
}

#[test]
fn set_has_the_options_of_the_prompt() {
    let script = "set -bH -o vi; case $- in *b*H*) echo both;; esac; shopt -qo vi && echo vi
set +bH -o emacs; shopt -qo vi || echo emacs; echo $-";
    assert_eq!(stdout(script), "both\nvi\nemacs\nhB\n");
    // A script has no history to expand.
    assert_eq!(stdout("set -H; echo a!!b"), "a!!b\n");
}

#[test]
fn history_expansion_like_bash() {
    let history = [
        "ls -l /usr/share/doc.txt 'a b'",
        "cat a.c b.c | sort -u >out 2>&1",
        "tar cf x.tar dir",
    ];
    let expand = |line: &str| match intentshell::histexp::expand(line, &history) {
        Ok(Some(e)) => e.text,
        Ok(None) => "(none)".to_string(),
        Err(e) => e,
    };
    for (line, expected) in [
        ("sudo !!", "sudo tar cf x.tar dir"),
        ("echo !$ !^ !:1-2", "echo dir cf cf x.tar"),
        ("!-2:*", "a.c b.c | sort -u > out 2>&1"),
        ("!1:2:t:r", "doc"),
        ("!ls:$", "'a b'"),
        ("!?doc?:%", "/usr/share/doc.txt"),
        ("!!:gs/tar/zip/", "zip cf x.zip dir"),
        ("!!:0;x", "tar;x"),
        ("^tar^zip^ more", "zip cf x.tar dir more"),
        ("echo '!!' \\!! a != b [!a] $! ${!x} hi! \"x!\"", "(none)"),
        ("echo a # !!", "(none)"),
        ("!nosuch", "!nosuch: event not found"),
        ("!!:9", "!!:9: bad word specifier"),
    ] {
        assert_eq!(expand(line), expected, "{line}");
    }
    let shown = intentshell::histexp::expand("!!:p", &history).unwrap();
    assert!(shown.unwrap().only_print);
}

/// Type `steps` at a prompt. Each waits for its text on the screen first.
#[cfg(unix)]
fn type_at_prompt(steps: &[(&str, &str)], last: &str) {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::FromRawFd;
    use std::time::{Duration, Instant};

    let d = dir();
    std::fs::write(d.join("file one"), "").unwrap();
    let (mut master, mut slave) = (0, 0);
    let null = std::ptr::null_mut();
    // SAFETY: both numbers are written before they are read.
    let opened = unsafe { libc::openpty(&mut master, &mut slave, null, null as _, null as _) };
    assert_eq!(opened, 0);
    // SAFETY: nothing else has the two descriptors.
    let (mut master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    let mut child = Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("--norc")
        .current_dir(&d)
        .env("INTENTSHELL_HOME", d.join("home"))
        .env("INTENTSHELL_LOG", "off")
        .env("INTENTSHELL_AUTO_INTENT", "0")
        .env("NO_COLOR", "1")
        .env("TERM", "xterm")
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut reader = master.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n @ 1..) = reader.read(&mut buf) {
            let _ = tx.send(buf[..n].to_vec());
        }
    });
    let mut seen: Vec<u8> = Vec::new();
    let mut wait = |what: &str| {
        let start = Instant::now();
        loop {
            let text = String::from_utf8_lossy(&seen).into_owned();
            if let Some(at) = text.find(what) {
                seen = text.as_bytes()[at + what.len()..].to_vec();
                return true;
            }
            if start.elapsed() > Duration::from_secs(20) {
                eprintln!("no {what:?} in {text:?}");
                return false;
            }
            if let Ok(more) = rx.recv_timeout(Duration::from_millis(50)) {
                seen.extend(more);
            }
        }
    };
    let mut ok = true;
    for (what, keys) in steps {
        ok = ok && wait(what);
        master.write_all(keys.as_bytes()).unwrap();
    }
    ok = ok && wait(last);
    let _ = child.kill();
    let _ = child.wait();
    assert!(ok, "{steps:?}");
}

#[test]
#[cfg(unix)]
fn tab_asks_the_rules() {
    type_at_prompt(
        &[
            ("❯ ", "complete -W 'alpha beta bravo' echo\r"),
            ("echo\r", "echo al\tend\r"),
            // Several are listed.
            ("\nalpha end\r\n", "echo b\t"),
            ("beta  bravo", "\x15complete -f echo\r"),
            ("-f echo\r", "echo fi\t\r"),
            (
                "\nfile one\r\n",
                "f() { COMPREPLY=(\"$2/$3/$COMP_CWORD/$COMP_POINT\"); }\r",
            ),
            ("; }\r", "complete -F f echo\r"),
            ("-F f echo\r", "echo é x=y\t\r"),
        ],
        "\né x=y/=/4/10\r\n",
    );
}

#[test]
#[cfg(unix)]
fn keys_can_be_bound() {
    type_at_prompt(
        &[
            ("❯ ", "bind '\"\\C-t\": \"echo mac\\C-m\"'\r"),
            ("❯ ", "\x14"),
            (
                "\nmac\r\n",
                "bind -x '\"\\C-g\": READLINE_LINE=\"echo $READLINE_LINE$READLINE_POINT\"'\r",
            ),
            ("POINT\"'\r", "abc\x07"),
            ("echo abc3", "\r"),
            // Several lines that are pasted run one after the other, and a
            // command may read the next one.
            ("\nabc3\r\n", "read x\rval\recho \"<$x>\"\r"),
        ],
        "\n<val>\r\n",
    );
}

#[test]
#[cfg(unix)]
fn vi_history_and_jobs_at_the_prompt() {
    type_at_prompt(
        &[
            ("❯ ", "set -o vi; set -bH\r"),
            ("-bH\r", "echo a b c\x1b"),
            ("echo a b c", "0wcwX\x1b"),
            ("echo X b c", "w.w.\r"),
            ("\nX X X\r\n", "echo !$ !:1\r"),
            ("\necho X X\r\n", "sleep 1 &\r"),
            // It is told while a line is being typed, which stays.
            ("[1]", "echo par"),
            ("done  sleep 1", "tial\r"),
        ],
        "\npartial\r\n",
    );
}
