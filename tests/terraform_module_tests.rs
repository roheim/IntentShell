//! The terraform module (`tf`), against a fake terraform that replays plans.
#![cfg(unix)]

#[path = "common/toolbox.rs"]
mod toolbox;
use toolbox::Toolbox;

/// `changes` and `drift` are the JSON lists a plan holds.
fn setup(tag: &str, changes: &str, drift: &str) -> Toolbox {
    let t = Toolbox::new("terraform", env!("CARGO_BIN_EXE_ish-module-terraform"), tag).tool(
        "terraform",
        "echo \"terraform $*\" >> \"$CALLS\"\n\
         case \"$1\" in\n\
           workspace) echo prod ;;\n\
           plan) for a in \"$@\"; do case $a in -out=*) echo saved > \"${a#-out=}\" ;; esac; done ;;\n\
           show) cat \"$BOX/plan.json\" ;;\n\
           apply) for a in \"$@\"; do f=$a; done; cat \"$f\" ;;\n\
           output) echo '{\"url\":{\"value\":\"http://x\"},\"key\":{\"value\":\"hush\",\"sensitive\":true}}' ;;\n\
           state) echo 'module.web.aws_instance.a[0]' ;;\n\
         esac",
    );
    t.file("work/main.tf", "");
    t.file(
        "plan.json",
        &format!("{{\"resource_changes\":{changes},\"resource_drift\":{drift}}}"),
    );
    t.env("TERRAFORM_BIN", "terraform")
}

const CREATE: &str = r#"[{"address":"a.new","change":{"actions":["create"]}}]"#;
const DELETE: &str = r#"[{"address":"a.gone","change":{"actions":["delete"]}}]"#;

#[test]
fn plan_is_summed_up() {
    let t = setup("plan", CREATE, DELETE);
    let (out, code) = t.run("tf plan --var a=1 --target a.new");
    assert_eq!(code, 2, "{out}");
    assert!(
        out.contains("a.new") && out.contains("1 to create"),
        "{out}"
    );
    assert!(out.contains("changed outside Terraform: 1"), "{out}");
    assert!(
        t.calls().contains("-var=a=1 -target=a.new"),
        "{}",
        t.calls()
    );
    let (out, code) = t.run("tf drift");
    assert!(
        code == 2 && out.contains("deleted") && out.contains("a.gone"),
        "{out}"
    );
}

#[test]
fn apply_uses_the_plan_that_was_shown() {
    let t = setup("apply", CREATE, "[]");
    let (out, code) = t.run("tf apply");
    assert!(code == 1 && out.contains("nothing was changed"), "{out}");
    assert!(!t.calls().contains("terraform apply"), "{}", t.calls());
    let (out, code) = t.run("hook add tf:applied 'echo done'\ntf apply --yes");
    assert_eq!(code, 0, "{out}");
    // The fake prints the plan file it was given.
    assert!(out.contains("saved"), "{out}");
    assert!(out.contains("done prod 1 to create"), "{out}");
}

#[test]
fn yes_alone_does_not_delete() {
    let t = setup("delete", DELETE, "[]");
    for cmd in ["tf apply --yes", "tf destroy --yes", "tf destroy"] {
        let (out, code) = t.run(cmd);
        assert!(code == 1 && out.contains("--allow-destroy"), "{cmd}: {out}");
    }
    assert!(!t.calls().contains("terraform apply"), "{}", t.calls());
    let (out, code) = t.run("tf destroy --yes --allow-destroy");
    assert_eq!(code, 0, "{out}");
    assert!(t.calls().contains("-destroy") && t.calls().contains("terraform apply"));
}

#[test]
fn nothing_to_do_and_nothing_here() {
    let t = setup("none", "[]", "[]");
    let (out, code) = t.run("tf plan");
    assert!(code == 0 && out.contains("no changes"), "{out}");
    let (out, code) = t.run("cd /\ntf plan");
    assert!(code == 1 && out.contains("no .tf files"), "{out}");
}

#[test]
fn state_and_outputs() {
    let t = setup("state", "[]", "[]");
    let (out, _) = t.run("tf state\ntf outputs\ntf outputs --json");
    assert!(out.contains("aws_instance"), "{out}");
    assert!(out.contains("http://x") && !out.contains("hush"), "{out}");
}

#[test]
fn no_plan_file_is_left_behind() {
    let t = setup("left", CREATE, "[]");
    t.run("tf plan\ntf apply\ntf apply --yes");
    let left = std::fs::read_dir(t.path("ish/terraform")).unwrap().count();
    assert_eq!(left, 0);
}
