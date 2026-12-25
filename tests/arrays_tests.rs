//! Arrays as `bash` writes them, checked by running the `ish` binary.

use std::process::{Command, Stdio};

/// Run `script` with `ish -c`: standard output and standard error.
fn run(script: &str) -> (String, String) {
    let home = std::env::temp_dir().join(format!("ish-arrays-{}", std::process::id()));
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .args(["--norc", "-c", script])
        .env("INTENTSHELL_HOME", &home)
        .env("INTENTSHELL_AUTO_INTENT", "0")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .expect("ish runs");
    (
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn check(script: &str, expected: &str) {
    let (out, err) = run(script);
    assert_eq!(out, expected, "{script}\n{err}");
}

#[test]
fn arrays_in_parentheses() {
    check(
        "a=(x 'y z' w); echo ${a[1]} ${#a[@]}; for i in \"${a[@]}\"; do echo \"<$i>\"; done",
        "y z 3\n<x>\n<y z>\n<w>\n",
    );
    check("a=(x y); echo \"pre-${a[@]}-post\"", "pre-x y-post\n");
    check("a=(x y); IFS=,; echo \"${a[*]}\"", "x,y\n");
    check("a=( # why\n one\n two # two\n); echo ${#a[@]}", "2\n");
    check(
        "a=(); echo ${#a[@]}; for i in \"${a[@]}\"; do echo no; done",
        "0\n",
    );
    check(
        "a=([2]=two [0]=zero three); echo ${a[0]} ${a[1]} ${a[2]}",
        "zero three two\n",
    );
    check("a=(1 2) echo ok; echo a=x", "ok\na=x\n");
}

#[test]
fn items_change_one_by_one() {
    check(
        "a=(x y); a[1]=q; a[1]+=r; a+=(z); echo $a ${a[-1]}; a[4]=e; echo ${#a[@]}",
        "x qr z z\n5\n",
    );
    check("a=(1 2 3); unset 'a[0]'; echo $a ${#a[@]}", "2 3 2\n");
    check(
        "i=1; a=(5 6 7); a[i+1]=9; echo ${a[2]} ${a[$i]} ${a[i]}",
        "9 6 6\n",
    );
    check(
        "a=(1 2 3); s=0; for ((j=0; j<${#a[@]}; j++)); do ((s+=a[j])); done; ((a[0]*=5, ++a[1])); echo $s ${a[0]} ${a[1]} $((a[2]-1))",
        "6 5 3 2\n",
    );
    check(
        "s=text; echo ${s[0]} ${#s[@]}; echo ${#none[@]}",
        "text 1\n0\n",
    );
    let (_, err) = run("a=(1); a[-5]=x; echo $a");
    assert!(err.contains("there is no such place"), "{err}");
    let (_, err) = run("readonly r=(1 2); r[0]=5");
    assert!(err.contains("readonly variable"), "{err}");
}

#[test]
fn operators_work_on_items() {
    check(
        "a=(one two three); echo \"${a[@]:1:2}\" \"${a[@]/t/T}\" ${#a[2]} \"${a[9]:-none}\" ${a[0]^^}",
        "two three one Two Three 5 none ONE\n",
    );
    check(
        "a=(b c); echo ${!a[@]}; b=(\"${a[@]}\"); echo ${#b[@]}",
        "0 1\n2\n",
    );
    check(
        "p=/a/b/a; echo ${p/#\\/a/X} ${p/%a/Z} ${p/#b/N} ${p/%/!}; a=(1 2); echo ${a[@]/#/n}",
        "X/b/a /a/b/Z /a/b/a /a/b/a!\nn1 n2\n",
    );
}

#[test]
fn names_as_keys() {
    check(
        "declare -A m; m[one]=1; m['two words']=2; k=three; m[$k]=3
        echo ${m[one]} \"${m[two words]}\" ${m[$k]} ${#m[@]}; echo ${!m[@]}; echo ${m[@]}",
        "1 2 3 3\none two words three\n1 2 3\n",
    );
    check(
        "declare -A m=([a]=1 [b]='x y'); m+=([c]=3); unset 'm[a]'; for k in \"${!m[@]}\"; do echo \"$k=${m[$k]}\"; done",
        "b=x y\nc=3\n",
    );
    check(
        "declare -A n; for w in x y x; do ((n[$w]++)); done; echo ${n[x]} $((n[y] + 1))",
        "2 2\n",
    );
    check(
        "declare -A m=([k]=v); [[ -v m[k] ]] && echo yes; [[ -v m[q] ]] || echo no; (m[k]=w); echo ${m[k]}",
        "yes\nno\nv\n",
    );
    // What `declare -p` prints makes the same variable again.
    check(
        "declare -A m=([a b]=\"it's\"); a=(1 '2 3'); m=$(declare -p m); a=$(declare -p a); echo \"$a\"",
        "declare -a a=('1' '2 3')\n",
    );
    let (_, err) = run("declare -A m; m=(a b)");
    assert!(err.contains("write the keys"), "{err}");
}

#[test]
fn references_reach_the_caller() {
    check(
        "f() { local -n r=$1; r=(made here); }; f x; echo ${#x[@]} ${x[1]}",
        "2 here\n",
    );
    check(
        "g() { local -n t=$1; t[key]=v; }; f() { local -n s=$1; g s; }; declare -A m; f m; echo ${m[key]}",
        "v\n",
    );
    check(
        "x=1; declare -n r=x; r=2; echo $x $r; declare +n r; echo \"[$r]\"",
        "2 2\n[]\n",
    );
    check(
        "f() { local a=(1 2 3); local -A m=([k]=v); echo ${#a[@]} ${m[k]}; }; f; echo \"[$a]\"",
        "3 v\n[]\n",
    );
    let (_, err) = run("declare -n r=r");
    assert!(err.contains("stand for itself"), "{err}");
}
