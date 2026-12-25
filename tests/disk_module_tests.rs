//! The disk module (`space`), on small trees in a temporary directory.
#![cfg(unix)]

#[path = "common/toolbox.rs"]
mod toolbox;
use toolbox::Toolbox;

fn setup(tag: &str) -> Toolbox {
    Toolbox::new("disk", env!("CARGO_BIN_EXE_ish-module-disk"), tag)
}

fn kb(n: usize) -> String {
    "x".repeat(n * 1024)
}

#[test]
fn top_and_files_put_the_biggest_first() {
    let t = setup("top");
    t.file("work/small/a", &kb(10));
    t.file("work/big/deep/b.bin", &kb(500));
    // A second name for the same data takes no more space.
    std::fs::hard_link(t.path("work/big/deep/b.bin"), t.path("work/big/again")).unwrap();
    // A link is not followed.
    std::os::unix::fs::symlink(t.path("work/big"), t.path("work/link")).unwrap();
    let (out, code) = t.run("space top --json");
    assert_eq!(code, 0, "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v[0]["path"], "big");
    let bytes = v[0]["bytes"].as_u64().unwrap();
    assert!((500 * 1024..900 * 1024).contains(&bytes), "{out}");
    let (out, _) = t.run("space files --min 100K");
    assert!(
        out.contains("b.bin") != out.contains("again") && !out.contains("small"),
        "{out}"
    );
}

#[test]
fn check_warns_about_full_drives() {
    let t = setup("check").tool(
        "df",
        "echo 'Filesystem 1024-blocks Used Available Capacity Mounted on'\n\
         [ \"$1\" = -Pk ] && printf '/dev/a 1000 950 50 95%% /data\\n/dev/b 1000 100 900 10%% /\\n'\n\
         [ \"$1\" = -Pi ] && printf '/dev/b 1000 100 900 10%% /\\n'\nexit 0",
    );
    let (out, code) = t.run("space check");
    assert!(
        code == 1 && out.contains("/data") && out.contains("95%"),
        "{out}"
    );
    let (out, code) = t.run("space check --warn 99");
    assert!(
        code == 0 && out.contains("every drive is below 99%"),
        "{out}"
    );
}

#[test]
fn clean_lists_first_and_deletes_only_caches() {
    let t = setup("clean");
    let cached = t.file("home/.npm/_cacache/x/y", &kb(100));
    let kept = t.file("home/.npm/config", "keep");
    let outside = t.file("outside/z", "keep");
    std::os::unix::fs::symlink(t.path("outside"), t.path("home/.npm/_cacache/link")).unwrap();
    let (out, code) = t.run("space clean --only npm");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("npm") && out.contains("nothing was deleted"),
        "{out}"
    );
    assert!(cached.exists());
    let (out, code) = t.run("space clean --only npm --yes");
    assert!(code == 0 && out.contains("freed"), "{out}");
    assert!(!cached.exists() && kept.exists() && outside.exists());
}

#[test]
fn a_cache_that_is_a_link_is_left_alone() {
    let t = setup("link");
    let precious = t.file("precious/file", &kb(50));
    std::fs::create_dir_all(t.path("home/.npm")).unwrap();
    std::os::unix::fs::symlink(t.path("precious"), t.path("home/.npm/_cacache")).unwrap();
    let (out, _) = t.run("space clean --only npm --yes");
    assert!(
        out.contains("nothing to clean") && precious.exists(),
        "{out}"
    );
}

#[test]
fn the_trash_is_only_emptied_on_request() {
    let t = setup("trash");
    for d in ["home/.Trash/x", "home/.local/share/Trash/files/x"] {
        t.file(d, &kb(20));
    }
    let (out, _) = t.run("space clean --json");
    assert!(!out.contains("trash"), "{out}");
    let (out, _) = t.run("space clean --trash --json");
    assert!(out.contains("trash"), "{out}");
    let (_, code) = t.run("space clean --only everything");
    assert_eq!(code, 1);
}

#[test]
fn builds_need_a_project_beside_them() {
    let t = setup("builds");
    t.file("work/app/package.json", "{}");
    let modules = t.file("work/app/node_modules/m/index.js", &kb(30));
    let loose = t.file("work/loose/node_modules/m.js", "x");
    let mine = t.file("work/photos/target/a.jpg", "x");
    let (out, _) = t.run("space builds");
    assert!(out.contains("no build output older than 30 days"), "{out}");
    let (out, _) = t.run("space builds --older 0");
    assert!(
        out.contains("app/node_modules") && !out.contains("loose") && !out.contains("photos"),
        "{out}"
    );
    assert!(modules.exists());
    t.run("space builds --older 0 --yes");
    assert!(!modules.exists() && loose.exists() && mine.exists());
}
