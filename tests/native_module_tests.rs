//! Native (binary) modules: an executable that answers `--ish-manifest` and
//! provides commands. The test module here is a tiny shell script, but any
//! language works (Rust, C, C++, Go).
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

fn setup(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ish-native-{}-{tag}", std::process::id()));
    let m = d.join("modules").join("demo");
    std::fs::create_dir_all(&m).unwrap();
    let bin = m.join("module.bin");
    std::fs::write(
        &bin,
        "#!/bin/sh\n\
         if [ \"$1\" = --ish-manifest ]; then\n\
           printf 'description: demo native module\\nversion: 1.2.3\\ncommand: demo\\ncommand: demo2\\n'; exit 0; fi\n\
         echo \"$1:$2:$INTENTSHELL_HOME\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn ish(home: &PathBuf, script: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_ish"))
        .arg("-c")
        .arg(script)
        .env("INTENTSHELL_HOME", home)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn native_module_runs_commands_in_pipelines_and_unloads() {
    let home = setup("a");
    let out = ish(
        &home,
        "module load demo\ndemo hi | cat\nmodule info demo\nmodule unload demo\ndemo hi",
    );
    let _ = std::fs::remove_dir_all(&home);
    assert!(
        out.contains(&format!("demo:hi:{}", home.display())),
        "{out}"
    );
    assert!(out.contains("commands:  demo demo2"), "{out}");
    assert!(out.contains("1.2.3"), "{out}");
    assert!(out.contains("command not found: demo"), "{out}");
}

#[test]
fn native_module_listed_and_loaded_by_path() {
    let home = setup("b");
    let out = ish(&home, "module list");
    assert!(out.contains("demo native module"), "{out}");
    let path = home.join("modules/demo");
    let out = ish(&home, &format!("module load {}\ndemo2 x", path.display()));
    let _ = std::fs::remove_dir_all(&home);
    assert!(out.contains("demo2:x:"), "{out}");
}

#[test]
fn native_module_hooks_info_and_events() {
    let home = setup("c");
    let bin = home.join("modules/demo/module.bin");
    std::fs::write(
        &bin,
        "#!/bin/sh\n\
         case \"$1\" in\n\
           --ish-manifest) printf 'description: d\\nversion: 1\\ncommand: demo\\nhook: demo:ping\\ninfo: demoinfo\\n'; exit 0;;\n\
           --ish-hook) echo \"HOOK $2 $3\"; exit 0;;\n\
           --ish-info) echo 'answer=42'; exit 0;;\n\
         esac\n\
         printf 'demo:ping\\tone\\n' >> \"$ISH_EVENT_FILE\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = ish(&home, "module load demo\ninfo demoinfo\ndemo");
    let _ = std::fs::remove_dir_all(&home);
    assert!(out.contains("42"), "{out}");
    assert!(out.contains("HOOK demo:ping one"), "{out}");
}

#[test]
fn native_module_can_run_script_in_the_shell() {
    let home = setup("d");
    let bin = home.join("modules/demo/module.bin");
    std::fs::write(
        &bin,
        "#!/bin/sh\n\
         if [ \"$1\" = --ish-manifest ]; then printf 'description: d\\nversion: 1\\ncommand: demo\\n'; exit 0; fi\n\
         printf '!export DEMO_OUT=hello\\n' >> \"$ISH_EVENT_FILE\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = ish(&home, "module load demo\ndemo\necho got=$DEMO_OUT");
    let _ = std::fs::remove_dir_all(&home);
    assert!(out.contains("got=hello"), "{out}");
}

#[test]
fn embedded_module_manifest_and_info() {
    let bin = env!("CARGO_BIN_EXE_ish-module-nginx");
    let m = Command::new(bin).arg("--ish-manifest").output().unwrap();
    let text = String::from_utf8_lossy(&m.stdout);
    assert!(
        text.contains("command: ngx") && text.contains("info: nginx") && text.contains("env: NGX_"),
        "{text}"
    );
    let home = std::env::temp_dir().join(format!("ish-native-info-{}", std::process::id()));
    let out = ish(&home, &format!("module load {bin}\ninfo nginx"));
    let _ = std::fs::remove_dir_all(&home);
    assert!(out.contains("running"), "{out}");
}

#[test]
fn event_sink_receives_custom_events() {
    use intentshell::shell::Shell;
    let file = std::env::temp_dir().join(format!("ish-sink-{}", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let mut shell = Shell::new(false);
    shell.event_sink = Some(file.clone());
    intentshell::hooks::run(&mut shell, "demo:ev", &["a".to_string(), "b".to_string()]);
    intentshell::hooks::run(&mut shell, "startup", &[]);
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    assert_eq!(text, "demo:ev\ta\tb\n");
}
