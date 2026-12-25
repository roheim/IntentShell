//! `tf`: a native IntentShell module for Terraform and OpenTofu.
//!
//! `tf apply` always plans first, shows what the plan does, asks, and then
//! applies exactly that saved plan. `TERRAFORM_BIN` chooses the program.

#[path = "../modcommon/lib.rs"]
mod common;

use common::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

const VERSION: &str = "0.8.0";
const DESCRIPTION: &str = "Terraform and OpenTofu: readable plans, confirmed applies, drift";

const HELP: &str = "\
tf - Terraform and OpenTofu, with a look before every change

  tf plan [OPTIONS]             what would change, in short; exit 2 if anything would
  tf apply [OPTIONS] [--yes]    plan, show it, ask, then apply exactly that plan
  tf destroy [OPTIONS] [--yes]  the same for deleting everything
  tf drift [--json]             what was changed outside Terraform; exit 2 if anything
  tf state [FILTER] [--json]    resources Terraform manages
  tf outputs [--json]           output values (sensitive ones are hidden)
  tf workspace [NAME]           list workspaces, or switch to NAME
  tf check                      formatting and configuration errors
  tf init [ARGUMENTS]           the program's own init

OPTIONS: --var NAME=VALUE, --var-file FILE and --target ADDRESS, each as often as
needed; --full shows the program's complete plan; --json (tf plan only).

A plan that deletes or replaces something asks for the workspace name instead
of a y. In scripts, --yes is needed, and --allow-destroy too for such a plan.
The program is terraform, else tofu; set TERRAFORM_BIN to choose.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(match args.first().map(String::as_str) {
        Some("--ish-manifest") => {
            println!(
                "description: {DESCRIPTION}\nversion: {VERSION}\ncommand: tf\ninfo: terraform"
            );
            0
        }
        Some("--ish-info") => info(),
        Some("tf") => finish("tf", dispatch(&args[1..])),
        _ => {
            eprintln!("ish-module-terraform: run it through IntentShell: module load terraform");
            2
        }
    });
}

fn program() -> Result<String, String> {
    if let Some(p) = env_var("TERRAFORM_BIN") {
        return if have(&p) || is_executable(Path::new(&p)) {
            Ok(p)
        } else {
            Err(format!("TERRAFORM_BIN={p} was not found"))
        };
    }
    ["terraform", "tofu"]
        .into_iter()
        .find(|p| have(p))
        .map(String::from)
        .ok_or_else(|| "neither terraform nor tofu is installed (or set TERRAFORM_BIN)".into())
}

fn info() -> i32 {
    let Ok(p) = program() else {
        println!("program=none");
        return 0;
    };
    println!("program={p}");
    if has_config() {
        if let Ok(w) = workspace(&p) {
            println!("workspace={w}");
        }
    }
    0
}

fn has_config() -> bool {
    std::fs::read_dir(".").is_ok_and(|d| {
        d.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            [".tf", ".tf.json", ".tofu", ".tofu.json"]
                .iter()
                .any(|x| n.ends_with(x))
        })
    })
}

fn dispatch(args: &[String]) -> Outcome {
    let sub = args.first().map(String::as_str).unwrap_or("help");
    if matches!(sub, "help" | "-h" | "--help") {
        print!("{HELP}");
        return Ok(0);
    }
    let rest = Args::new(&args[1..]);
    let run: fn(&str, Args) -> Outcome = match sub {
        "plan" => cmd_plan,
        "apply" => |p, a| cmd_apply(p, a, false),
        "destroy" => |p, a| cmd_apply(p, a, true),
        "drift" => cmd_drift,
        "state" => cmd_state,
        "outputs" | "output" => cmd_outputs,
        "workspace" | "ws" => cmd_workspace,
        "check" => cmd_check,
        "init" => {
            let p = program()?;
            let mut argv = vec![p.as_str(), "init"];
            argv.extend(args[1..].iter().map(String::as_str));
            return inherit(&argv);
        }
        other => return Err(format!("unknown command '{other}' (try: tf help)")),
    };
    let p = program()?;
    if !has_config() {
        return Err("there are no .tf files in this directory".into());
    }
    run(&p, rest)
}

/// Terraform colours its output even in a pipe, unless told not to.
fn plain() -> Option<&'static str> {
    use std::io::IsTerminal;
    (env_var("NO_COLOR").is_some() || !std::io::stdout().is_terminal()).then_some("-no-color")
}

fn workspace(p: &str) -> Result<String, String> {
    capture(&[p, "workspace", "show"]).map(|s| s.trim().to_string())
}

// ------------------------------------------------------------------- plan --

/// A saved plan. It can hold secrets, so it lives in a directory only its
/// owner can enter, and goes away with this value.
struct PlanFile {
    dir: PathBuf,
}

impl PlanFile {
    fn new() -> Result<PlanFile, String> {
        let base = state_dir("terraform")?;
        // Ctrl-C at the question leaves a plan behind; clear those out later.
        for old in std::fs::read_dir(&base).into_iter().flatten().flatten() {
            let age = old.metadata().and_then(|m| m.modified());
            let stale = age.is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 86400));
            if stale && old.file_name().to_string_lossy().starts_with("plan-") {
                let _ = std::fs::remove_dir_all(old.path());
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = base.join(format!("plan-{}-{stamp}", std::process::id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(PlanFile { dir })
    }

    fn path(&self) -> String {
        self.dir.join("plan").display().to_string()
    }
}

impl Drop for PlanFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The options that go through to `plan`.
fn plan_options(a: &mut Args) -> Result<Vec<String>, String> {
    let mut v = vec![];
    for (ours, theirs) in [
        (["--var", "-var"], "-var"),
        (["--var-file", "-var-file"], "-var-file"),
        (["--target", "-target"], "-target"),
    ] {
        while let Some(x) = a.value(&ours)? {
            v.push(format!("{theirs}={x}"));
        }
    }
    Ok(v)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Action {
    Delete,
    Replace,
    Update,
    Create,
    Import,
    Move,
    Forget,
}

impl Action {
    /// Words for "N to X".
    fn verb(self) -> &'static str {
        match self {
            Action::Delete => "delete",
            Action::Replace => "replace",
            Action::Update => "change",
            Action::Create => "create",
            Action::Import => "import",
            Action::Move => "move",
            Action::Forget => "forget",
        }
    }
}

#[derive(Debug, PartialEq)]
struct Change {
    action: Action,
    address: String,
    /// Top-level attributes that differ, or why it is replaced.
    detail: String,
}

fn action_of(rc: &Value) -> Option<Action> {
    let c = &rc["change"];
    let names: Vec<&str> = c["actions"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    match names[..] {
        ["create"] => Some(Action::Create),
        ["update"] => Some(Action::Update),
        ["delete"] => Some(Action::Delete),
        ["forget"] => Some(Action::Forget),
        ["create", "delete"] | ["delete", "create"] => Some(Action::Replace),
        ["create", "forget"] => Some(Action::Create),
        _ if !c["importing"].is_null() => Some(Action::Import),
        _ if rc["previous_address"].is_string() => Some(Action::Move),
        _ => None,
    }
}

/// Names of the attributes that change. Never their values: they may be secret.
fn changed_keys(c: &Value) -> Vec<String> {
    let empty = serde_json::Map::new();
    let get = |k: &str| c[k].as_object().unwrap_or(&empty);
    let (before, after, unknown) = (get("before"), get("after"), get("after_unknown"));
    let keys: std::collections::BTreeSet<&String> = before
        .keys()
        .chain(after.keys())
        .chain(unknown.keys())
        .collect();
    let is_unknown = |v: Option<&Value>| match v {
        Some(Value::Bool(b)) => *b,
        Some(v) => v.to_string().contains("true"),
        None => false,
    };
    keys.into_iter()
        .filter(|k| {
            is_unknown(unknown.get(*k))
                || before.get(*k).unwrap_or(&Value::Null) != after.get(*k).unwrap_or(&Value::Null)
        })
        .cloned()
        .collect()
}

/// `replace_paths` as attribute names.
fn replace_reasons(c: &Value) -> Vec<String> {
    let mut v: Vec<String> = c["replace_paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p[0].as_str().map(String::from))
        .collect();
    v.dedup();
    v
}

fn changes(list: &Value) -> Vec<Change> {
    let mut v: Vec<Change> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|rc| {
            let action = action_of(rc)?;
            let c = &rc["change"];
            let detail = match action {
                Action::Update => changed_keys(c).join(", "),
                Action::Replace => match replace_reasons(c) {
                    r if r.is_empty() => String::new(),
                    r => format!("because of {}", r.join(", ")),
                },
                Action::Move => format!("from {}", rc["previous_address"].as_str()?),
                _ => String::new(),
            };
            Some(Change {
                action,
                address: rc["address"].as_str()?.to_string(),
                detail,
            })
        })
        .collect();
    v.sort_by(|a, b| (a.action, &a.address).cmp(&(b.action, &b.address)));
    v
}

fn changed_outputs(plan: &Value) -> Vec<String> {
    plan["output_changes"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, c)| c["actions"] != serde_json::json!(["no-op"]))
        .map(|(k, _)| k.clone())
        .collect()
}

/// `2 to delete, 1 to create`
fn summary(list: &[Change]) -> String {
    let mut parts: Vec<String> = vec![];
    let mut i = 0;
    while i < list.len() {
        let a = list[i].action;
        let n = list[i..].iter().take_while(|c| c.action == a).count();
        parts.push(format!("{n} to {}", a.verb()));
        i += n;
    }
    parts.join(", ")
}

fn print_changes(list: &[Change], outputs: &[String]) {
    let rows: Vec<Vec<String>> = list
        .iter()
        .map(|c| {
            vec![
                c.action.verb().to_string(),
                c.address.clone(),
                c.detail.clone(),
            ]
        })
        .collect();
    if !rows.is_empty() {
        show(&["action", "resource", "detail"], &rows, false);
        println!("\n{}", summary(list));
    }
    if !outputs.is_empty() {
        println!("outputs that change: {}", outputs.join(", "));
    }
}

struct Plan {
    file: PlanFile,
    json: Value,
    list: Vec<Change>,
    outputs: Vec<String>,
}

/// Make a plan and read it back. A failure shows the program's own messages.
fn make_plan(p: &str, options: &[String]) -> Result<Plan, String> {
    let file = PlanFile::new()?;
    let out = format!("-out={}", file.path());
    let mut argv = vec![p, "plan", "-input=false", "-no-color", &out];
    argv.extend(options.iter().map(String::as_str));
    eprintln!("planning ...");
    let c = output(&argv)?;
    if c.code != 0 {
        return Err(format!("the plan failed\n{}", c.err.trim()));
    }
    // Warnings go to standard output, in the middle of the plan.
    if let Some(i) = c.out.find("Warning: ") {
        eprintln!("{}", c.out[i..].split("\n\n").next().unwrap_or_default());
    }
    let json: Value = serde_json::from_str(&capture(&[p, "show", "-json", &file.path()])?)
        .map_err(|e| format!("cannot read the plan: {e}"))?;
    Ok(Plan {
        list: changes(&json["resource_changes"]),
        outputs: changed_outputs(&json),
        file,
        json,
    })
}

impl Plan {
    fn is_empty(&self) -> bool {
        self.list.is_empty() && self.outputs.is_empty()
    }

    /// Resources that will be gone, a replaced one included.
    fn losses(&self) -> usize {
        self.list
            .iter()
            .filter(|c| matches!(c.action, Action::Delete | Action::Replace))
            .count()
    }

    fn print(&self, p: &str, full: bool) -> Result<(), String> {
        if full {
            inherit(&[p, "show", &self.file.path()])?;
        }
        print_changes(&self.list, &self.outputs);
        // Refreshing found these; the plan above already takes them into account.
        let drift = changes(&self.json["resource_drift"]);
        if !drift.is_empty() {
            println!("changed outside Terraform: {} (see: tf drift)", drift.len());
        }
        Ok(())
    }
}

fn counted(n: usize) -> String {
    format!("{n} resource{}", if n == 1 { "" } else { "s" })
}

fn change_json(list: &[Change]) -> Value {
    list.iter()
        .map(|c| serde_json::json!({"action": c.action.verb(), "resource": c.address, "detail": c.detail}))
        .collect::<Vec<_>>()
        .into()
}

fn cmd_plan(p: &str, mut a: Args) -> Outcome {
    let (json, full) = (a.flag(&["--json"]), a.flag(&["--full"]));
    let options = plan_options(&mut a)?;
    a.rest()?;
    let plan = make_plan(p, &options)?;
    if json {
        print_json(&serde_json::json!({
            "changes": change_json(&plan.list),
            "outputs": plan.outputs,
        }));
    } else if plan.is_empty() {
        println!("no changes: everything matches the configuration");
    } else {
        plan.print(p, full)?;
    }
    Ok(if plan.is_empty() { 0 } else { 2 })
}

fn cmd_apply(p: &str, mut a: Args, destroy: bool) -> Outcome {
    let yes = a.flag(&["-y", "--yes"]);
    let allow = a.flag(&["--allow-destroy"]);
    let full = a.flag(&["--full"]);
    let mut options = plan_options(&mut a)?;
    a.rest()?;
    if destroy {
        options.push("-destroy".into());
    }
    let ws = workspace(p)?;
    let plan = make_plan(p, &options)?;
    if plan.is_empty() {
        println!(
            "{}",
            if destroy {
                "there is nothing to delete"
            } else {
                "no changes: everything matches the configuration"
            }
        );
        return Ok(0);
    }
    plan.print(p, full)?;
    println!("workspace: {ws}");
    let losses = plan.losses();
    if losses == 0 {
        confirm("Apply this plan?", yes)?;
    } else if yes && !allow {
        return Err(format!(
            "nothing was changed: this plan deletes or replaces {}, so --yes needs --allow-destroy too",
            counted(losses)
        ));
    } else if !yes {
        if !interactive() {
            return Err(
                "nothing was changed: add --yes --allow-destroy to go ahead without a terminal"
                    .into(),
            );
        }
        confirm_word(
            &format!("This deletes or replaces {}.", counted(losses)),
            &ws,
        )?;
    }
    // Terraform refuses the plan if the state has changed since it was made.
    let file = plan.file.path();
    let mut argv = vec![p, "apply", "-input=false"];
    argv.extend(plain());
    argv.push(&file);
    let code = inherit(&argv)?;
    if code == 0 {
        let event = if destroy {
            "tf:destroyed"
        } else {
            "tf:applied"
        };
        fire(event, &[ws, summary(&plan.list)]);
    }
    Ok(code)
}

fn cmd_drift(p: &str, mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let mut options = plan_options(&mut a)?;
    a.rest()?;
    options.push("-refresh-only".into());
    let plan = make_plan(p, &options)?;
    let drift = changes(&plan.json["resource_drift"]);
    if json {
        print_json(&change_json(&drift));
    } else if drift.is_empty() {
        println!("no drift: the real resources match Terraform's state");
    } else {
        let rows: Vec<Vec<String>> = drift
            .iter()
            .map(|c| {
                let what = match c.action {
                    Action::Delete => "deleted",
                    _ => "changed",
                };
                vec![what.to_string(), c.address.clone(), c.detail.clone()]
            })
            .collect();
        show(&["outside", "resource", "detail"], &rows, false);
        println!("\n`tf apply` puts these back to what the configuration says");
    }
    Ok(if drift.is_empty() { 0 } else { 2 })
}

// ---------------------------------------------------------------- looking --

fn cmd_state(p: &str, mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    let filter = a.at_most_one("FILTER")?;
    let c = output(&[p, "state", "list"])?;
    if c.code != 0 && !c.err.contains("No state file was found") {
        return Err(c.err.trim().to_string());
    }
    let rows: Vec<Vec<String>> = c
        .out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| vec![l.trim().to_string(), type_of(l.trim()).to_string()])
        .filter(|r| matches(r, filter.as_deref()))
        .collect();
    show(&["resource", "type"], &rows, json);
    Ok(0)
}

/// The resource type in an address such as `module.a["x.y"].data.aws_ami.b[0]`.
fn type_of(address: &str) -> &str {
    let mut depth = 0;
    let mut starts = vec![0];
    for (i, c) in address.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            '.' if depth == 0 => starts.push(i + 1),
            _ => {}
        }
    }
    match starts[..] {
        [.., t, n] => &address[t..n - 1],
        _ => address,
    }
}

fn cmd_outputs(p: &str, mut a: Args) -> Outcome {
    let json = a.flag(&["--json"]);
    a.rest()?;
    let v: Value = serde_json::from_str(&capture(&[p, "output", "-json"])?)
        .map_err(|e| format!("cannot read the outputs: {e}"))?;
    let rows: Vec<Vec<String>> = v
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, o)| {
            let text = if o["sensitive"] == Value::Bool(true) {
                "(sensitive)".to_string()
            } else {
                match &o["value"] {
                    Value::String(s) => s.clone(),
                    x => x.to_string(),
                }
            };
            vec![k.clone(), text]
        })
        .collect();
    show(&["name", "value"], &rows, json);
    Ok(0)
}

fn cmd_workspace(p: &str, a: Args) -> Outcome {
    match a.at_most_one("NAME")? {
        None => inherit(&[p, "workspace", "list"]),
        Some(n) => inherit(&[p, "workspace", "select", &n]),
    }
}

fn cmd_check(p: &str, a: Args) -> Outcome {
    a.rest()?;
    // Exit 3 (terraform) or 2 (tofu) with a list means files need formatting.
    let f = output(&[p, "fmt", "-check", "-recursive", "-list=true"])?;
    let files: Vec<&str> = f.out.lines().filter(|l| !l.trim().is_empty()).collect();
    if !files.is_empty() {
        println!("not formatted (fix: {p} fmt -recursive):");
        for l in &files {
            println!("  {l}");
        }
    } else if f.code != 0 {
        eprintln!("{}", f.err.trim());
    }
    let mut argv = vec![p, "validate"];
    argv.extend(plain());
    let valid = inherit(&argv)?;
    Ok(i32::from(f.code != 0 || valid != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_changes_put_losses_first() {
        let rc = |addr: &str, actions: Value, extra: Value| {
            let mut change = json!({"actions": actions});
            for (k, v) in extra.as_object().unwrap() {
                change[k] = v.clone();
            }
            json!({"address": addr, "change": change})
        };
        let list = changes(&json!([
            rc("a.same", json!(["no-op"]), json!({})),
            rc("data.x", json!(["read"]), json!({})),
            rc("a.new", json!(["create"]), json!({})),
            rc(
                "a.edit",
                json!(["update"]),
                json!({
                    "before": {"size": 1, "name": "x", "password": "old"},
                    "after": {"size": 2, "name": "x", "password": "new"},
                    "after_unknown": {"etag": true, "tags": {}}
                })
            ),
            rc(
                "a.swap",
                json!(["delete", "create"]),
                json!({"replace_paths": [["zone"], ["disk", 0]]})
            ),
            rc("a.gone", json!(["delete"]), json!({})),
        ]));
        let addrs: Vec<&str> = list.iter().map(|c| c.address.as_str()).collect();
        assert_eq!(addrs, ["a.gone", "a.swap", "a.edit", "a.new"]);
        assert_eq!(list[1].detail, "because of zone, disk");
        assert_eq!(list[2].detail, "etag, password, size");
        assert_eq!(
            summary(&list),
            "1 to delete, 1 to replace, 1 to change, 1 to create"
        );
    }

    #[test]
    fn moves_and_imports() {
        let list = changes(&json!([
            {"address": "a.b", "previous_address": "a.a", "change": {"actions": ["no-op"]}},
            {"address": "a.c", "change": {"actions": ["no-op"], "importing": {"id": "x"}}},
        ]));
        assert_eq!(list[0].action, Action::Import);
        assert_eq!(list[1].detail, "from a.a");
    }

    #[test]
    fn resource_types() {
        assert_eq!(type_of("aws_instance.web"), "aws_instance");
        assert_eq!(type_of("module.a[\"x.y\"].data.aws_ami.b[0]"), "aws_ami");
    }
}
