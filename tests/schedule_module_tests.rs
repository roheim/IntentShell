//! The schedule module (`sched`), with a fake crontab, systemctl and /etc.
#![cfg(unix)]

#[path = "common/toolbox.rs"]
mod toolbox;
use toolbox::{read, Toolbox};

fn setup(tag: &str) -> Toolbox {
    let t = Toolbox::new("schedule", env!("CARGO_BIN_EXE_ish-module-schedule"), tag)
        .env("SCHEDULE_NOW", "2026-12-25 10:00")
        .tool(
            "crontab",
            "if [ \"$1\" = -l ]; then\n\
               [ -f \"$BOX/tab\" ] || { echo 'no crontab for me' >&2; exit 1; }\n\
               cat \"$BOX/tab\"\n\
             else cat > \"$BOX/tab\"; fi",
        )
        .tool("systemctl", "echo \"systemctl $*\" >> \"$CALLS\"");
    let etc = t.path("etc").display().to_string();
    t.env("SCHEDULE_ETC", &etc)
}

#[test]
fn add_list_pause_and_remove() {
    let t = setup("life");
    let (out, code) = t.run("sched add '30 2 * * *' 'date +%F >> /tmp/x' --name nightly");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("at 02:30 every day; next: Sat 2026-12-26 02:30"),
        "{out}"
    );
    let tab = t.path("tab");
    // In a crontab a bare % would cut the command short.
    let line = "# sched: nightly\n30 2 * * * date +\\%F >> /tmp/x\n";
    assert_eq!(read(&tab), line);

    let (out, code) = t.run("sched add '@daily' true --name nightly");
    assert!(code == 1 && out.contains("already"), "{out}");

    let (out, _) = t.run("sched off nightly\nsched list");
    assert!(read(&tab).contains("#off# 30 2"), "{out}");
    assert!(out.contains("nightly") && out.contains("off"), "{out}");
    t.run("sched on nightly");
    assert_eq!(read(&tab), line);

    let (_, code) = t.run("sched rm nightly");
    assert_eq!(code, 1);
    assert_eq!(read(&tab), line, "removed without a yes");
    t.run("sched rm nightly -y");
    assert_eq!(read(&tab), "");
    let (out, code) = t.run("sched restore -y");
    assert_eq!(code, 0, "{out}");
    assert_eq!(read(&tab), line);
}

#[test]
fn other_lines_of_the_crontab_survive() {
    let t = setup("keep");
    let mine = "# my jobs\nMAILTO=me\n\n0 1 * * * one\n5 5 * * * two";
    t.file("tab", mine);
    t.run("sched add '@hourly' true --name h\nsched rm 4 -y");
    assert_eq!(
        read(&t.path("tab")),
        "# my jobs\nMAILTO=me\n\n5 5 * * * two\n# sched: h\n@hourly true\n"
    );
}

#[test]
fn bad_schedules_are_refused() {
    let t = setup("bad");
    for when in ["61 * * * *", "0 0 31 2 *", "* * *", "@sometimes"] {
        let (out, code) = t.run(&format!("sched add '{when}' true"));
        assert_eq!(code, 1, "{when}: {out}");
    }
    assert!(!t.path("tab").exists());
}

#[test]
fn check_finds_broken_jobs() {
    let t = setup("check").tool(
        "systemctl",
        "case \"$*\" in\n\
           *--user*) ;;\n\
           *'*.timer'*) printf 'Id=bk.timer\\nActiveState=active\\nUnit=bk.service\\n' ;;\n\
           *) printf 'Id=bk.service\\nResult=exit-code\\nLoadState=loaded\\n' ;;\n\
         esac",
    );
    t.file(
        "tab",
        "0 1 * * * /no/such/tool\n0 0 30 2 * true\n0 9 * * * date +%F\n0 3 * * * true\n",
    );
    t.file("etc/cron.d/site", "0 4 * * * root true");
    let (out, code) = t.run("sched check");
    assert_eq!(code, 1, "{out}");
    for want in [
        "/no/such/tool does not exist",
        "it never runs",
        "unescaped %",
        "no newline",
        "bk.service failed at its last run (exit-code)",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert_eq!(out.lines().count(), 6, "{out}");
}

#[test]
fn check_is_quiet_about_good_jobs() {
    let t = setup("good");
    t.file(
        "tab",
        "PATH=/usr/bin:/bin\n0~30 1 * * * true\n@reboot [ -x /x ] && /x\n*/5 * * * * cd / && ls\n",
    );
    t.file("etc/crontab", "17 * * * * root cd / && true\n");
    let (out, code) = t.run("sched check");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("4 jobs checked"), "{out}");
}

#[test]
fn test_runs_a_job_with_crons_environment() {
    let t = setup("test");
    t.file(
        "tab",
        "GREETING=hi\n# sched: j\n0 1 * * * echo $GREETING $PATH; cat; exit 3%from stdin\n",
    );
    let (out, code) = t.run("sched test j");
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("hi /usr/bin:/bin\nfrom stdin"), "{out}");
}

#[test]
fn timers_are_made_and_removed() {
    let t = setup("timer");
    let (out, code) = t.run("sched add --timer --name bk '0 3 * * 1' 'echo $HOME 5%'");
    assert_eq!(code, 0, "{out}");
    let dir = t.path("home/.config/systemd/user");
    assert!(read(&dir.join("bk.timer")).contains("OnCalendar=Mon *-*-* 03:00:00"));
    assert!(read(&dir.join("bk.service")).contains("ExecStart=/bin/sh -c \"echo $$HOME 5%%\""));
    assert!(t.calls().contains("--user enable --now bk.timer"));
    t.run("sched rm bk -y");
    assert!(!dir.join("bk.timer").exists() && !dir.join("bk.service").exists());

    // A timer somebody else wrote is not ours to delete.
    t.file("home/.config/systemd/user/theirs.timer", "[Timer]\n");
    let (_, code) = t.run("sched rm theirs -y");
    assert_eq!(code, 1);
    assert!(dir.join("theirs.timer").exists());
}
