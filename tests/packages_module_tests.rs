//! The packages module (`pkg`), against fake package managers.
#![cfg(unix)]

#[path = "common/toolbox.rs"]
mod toolbox;
use toolbox::Toolbox;

fn apt(tag: &str) -> Toolbox {
    Toolbox::new("packages", env!("CARGO_BIN_EXE_ish-module-packages"), tag)
        .env("PACKAGES_MANAGER", "apt")
        .tool(
            "apt-get",
            "echo \"apt-get $*\" >> \"$CALLS\"\n\
             [ \"$1\" = -s ] && printf 'Inst jq (1.7 x)\\nInst libjq1 (1.7 x)\\nInst curl [8.4] (8.5 x)\\n'\nexit 0",
        )
        .tool("apt-cache", "echo 'jq - JSON processor'")
        .tool("apt-mark", "echo jq")
        .tool("apt", "echo 'curl/stable 8.5 amd64 [upgradable from: 8.4]'")
        .tool(
            "dpkg-query",
            "printf 'installed jq 1.7\\ninstalled libjq1:amd64 1.7\\nconfig-files old 1\\n'",
        )
}

#[test]
fn looks_things_up() {
    let t = apt("look");
    let (out, code) = t.run("pkg search json\npkg list\npkg outdated\ninfo packages");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("JSON processor"), "{out}");
    assert!(
        out.contains("libjq1:amd64") && !out.contains("old"),
        "{out}"
    );
    assert!(out.contains("8.4") && out.contains("8.5"), "{out}");
    let (out, _) = t.run("pkg list -e --json");
    assert!(
        out.contains("\"name\": \"jq\"") && !out.contains("libjq1"),
        "{out}"
    );
}

#[test]
fn nothing_is_installed_without_a_yes() {
    let t = apt("ask");
    let (out, code) = t.run("pkg install jq");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("sudo apt-get install jq"), "{out}");
    assert!(
        out.contains("install (2): jq libjq1") && out.contains("upgrade (1): curl"),
        "{out}"
    );
    assert!(out.contains("nothing was changed"), "{out}");
    let (_, code) = t.run("pkg install jq --dry-run");
    assert_eq!(code, 0);
    assert!(!t.calls().contains("sudo"), "{}", t.calls());
}

#[test]
fn yes_runs_it_and_fires_an_event() {
    let t = apt("yes");
    let (out, code) = t.run("hook add pkg:installed 'echo got'\npkg install jq -y");
    assert_eq!(code, 0, "{out}");
    assert!(
        t.calls().contains("sudo apt-get install jq -y"),
        "{}",
        t.calls()
    );
    assert!(out.contains("got jq"), "{out}");
}

#[test]
fn options_cannot_be_smuggled_in_as_names() {
    let t = apt("names");
    for bad in ["-- --allow-downgrades", "'a;b'", "--force"] {
        let (out, code) = t.run(&format!("pkg install -y {bad}"));
        assert_eq!(code, 1, "{bad}: {out}");
    }
    assert_eq!(t.calls(), "");
}

#[test]
fn arch_never_upgrades_in_part() {
    let t = Toolbox::new(
        "packages",
        env!("CARGO_BIN_EXE_ish-module-packages"),
        "arch",
    )
    .env("PACKAGES_MANAGER", "pacman")
    .tool("pacman", "echo \"pacman $*\" >> \"$CALLS\"");
    let (out, code) = t.run("pkg upgrade jq -y");
    assert!(code == 1 && out.contains("single packages"), "{out}");
    let (_, code) = t.run("pkg refresh");
    assert_eq!(code, 1);
    let (_, code) = t.run("pkg upgrade -y");
    assert_eq!(code, 0);
    assert!(
        t.calls().contains("sudo pacman -Syu --noconfirm"),
        "{}",
        t.calls()
    );
}

#[test]
fn homebrew_runs_without_sudo() {
    let t = Toolbox::new(
        "packages",
        env!("CARGO_BIN_EXE_ish-module-packages"),
        "brew",
    )
    .env("PACKAGES_MANAGER", "brew")
    .tool("brew", "echo \"brew $*\" >> \"$CALLS\"");
    let (out, code) = t.run("pkg install jq -y");
    assert_eq!(code, 0, "{out}");
    assert!(t
        .calls()
        .contains("brew install jq --dry-run\nbrew install jq\n"));
    assert!(!t.calls().contains("sudo"), "{}", t.calls());
}
