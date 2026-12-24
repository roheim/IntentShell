//! `kube`: a native IntentShell module for Kubernetes.
//!
//! The executable is `ish-module-kubernetes`. IntentShell runs it with
//! `--ish-manifest` on `module load`, and afterwards as `BIN kube ARGS...`.
//! It shells out to `kubectl` (or OpenShift's `oc`; set `KUBE_CLI` to a name or
//! path to choose), so it uses the same kubeconfig, contexts and login plugins.
//! Everything is read with `-o json`. Only the standard library and
//! `serde_json` are used.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: &str = "0.8.0";
const DESCRIPTION: &str = "Kubernetes: pods, logs, restart reasons and rolling restarts";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&args));
}

fn run(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("--ish-manifest") => {
            // `env: KUBE` also covers KUBECONFIG and KUBE_CLI set as plain shell variables.
            println!(
                "description: {DESCRIPTION}\nversion: {VERSION}\ncommand: kube\ninfo: kubernetes\nenv: KUBE"
            );
            0
        }
        Some("--ish-info") => info(),
        Some("kube") => dispatch(&args[1..]),
        _ => {
            eprintln!("ish-module-kubernetes: run it through IntentShell: module load kubernetes");
            2
        }
    }
}

const HELP: &str = "\
kube - Kubernetes from IntentShell

  kube pods [--bad] [-l SELECTOR] [--json] [FILTER]
                                pods; --bad keeps those that are not healthy
  kube restarts [--min N] [-l SELECTOR] [--json] [FILTER]
                                containers that restarted, latest first, and why
  kube logs NAME [-c CONTAINER] [--tail N] [-f] [-p] [-t] [--since T]
                 [--grep TEXT] [--errors]
                                last N (100) lines. NAME is a pod, a unique part of
                                its name, or TYPE/NAME (deploy/web) for all its pods;
                                -p reads the container that ran before a restart
  kube restart NAME... [--wait] [--timeout T] [--dry-run]
                                rolling restart of a deployment, statefulset or
                                daemonset; pod/NAME replaces one pod
  kube contexts [--json]        clusters in your kubeconfig; * is the current one

Everywhere: -n NAMESPACE, --context NAME; for pods, restarts and logs also
-A (all namespaces). Without them kubectl's current context and namespace are used.
Set KUBE_CLI to a name or path to use another kubectl.
";

fn dispatch(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("help");
    let rest = args.get(1..).unwrap_or_default();
    if matches!(sub, "help" | "-h" | "--help") {
        emit(HELP);
        return 0;
    }
    let cli = match Cli::detect() {
        Ok(c) => c,
        Err(m) => {
            eprintln!("kube: {m}");
            return 127;
        }
    };
    let result = match sub {
        "pods" | "ps" => cmd_pods(cli, rest),
        "restarts" => cmd_restarts(cli, rest),
        "logs" => cmd_logs(cli, rest),
        "restart" => cmd_restart(cli, rest),
        "contexts" => cmd_contexts(cli, rest),
        other => Err(format!("unknown command '{other}' (try: kube help)")),
    };
    result.unwrap_or_else(|m| {
        eprintln!("kube: {m}");
        1
    })
}

/// Fire a custom `kube:` event; the shell reads `ISH_EVENT_FILE` after the command.
fn fire(event: &str, args: &[&str]) {
    let Some(path) = std::env::var_os("ISH_EVENT_FILE") else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{event}\t{}", args.join("\t"));
    }
}

/// Print without panicking when the reader (`| head`) has gone away.
fn emit(text: &str) {
    let _ = std::io::stdout().write_all(text.as_bytes());
}

// ---------------------------------------------------------------- kubectl --

struct Cli {
    path: PathBuf,
    /// `--context`, `--namespace` and similar, put before every subcommand.
    global: Vec<String>,
}

impl Cli {
    fn detect() -> Result<Cli, String> {
        let path = match std::env::var("KUBE_CLI").ok().filter(|v| !v.is_empty()) {
            Some(v) => {
                let p = Path::new(&v);
                if p.components().count() > 1 {
                    p.is_file().then(|| p.to_path_buf())
                } else {
                    find_in_path(&v)
                }
                .ok_or_else(|| format!("KUBE_CLI={v} was not found"))?
            }
            None => find_in_path("kubectl")
                .or_else(|| find_in_path("oc"))
                .ok_or("kubectl is not installed (or set KUBE_CLI)")?,
        };
        Ok(Cli {
            path,
            global: Vec::new(),
        })
    }

    fn command(&self, args: &[String]) -> Command {
        let mut c = Command::new(&self.path);
        c.args(&self.global).args(args);
        c
    }

    /// Run with the terminal attached; returns the exit status.
    fn inherit(&self, args: &[String]) -> Result<i32, String> {
        self.command(args)
            .status()
            .map(|s| s.code().unwrap_or(1))
            .map_err(|e| format!("cannot run {}: {e}", self.path.display()))
    }

    /// Run a command that prints JSON; a failure becomes kubectl's own message.
    fn json(&self, args: &[&str]) -> Result<Value, String> {
        let out = self
            .command(&strings(args))
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {}: {e}", self.path.display()))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            // kubectl logs its retries first; the last line is the actual error
            let last = err.trim().lines().last().unwrap_or("").trim();
            return Err(if last.is_empty() {
                format!("kubectl {} failed ({})", args.join(" "), out.status)
            } else {
                last.to_string()
            });
        }
        serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("kubectl {}: unexpected output: {e}", args.join(" ")))
    }

    fn items(&self, args: &[&str]) -> Result<Vec<Value>, String> {
        Ok(list(&self.json(args)?["items"]).to_vec())
    }

    fn in_namespace(&self, ns: &str) -> Cli {
        let mut global = Vec::new();
        let mut it = self.global.iter();
        while let Some(a) = it.next() {
            if a == "--namespace" {
                it.next();
            } else {
                global.push(a.clone());
            }
        }
        global.extend(strings(&["--namespace", ns]));
        Cli {
            path: self.path.clone(),
            global,
        }
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .flat_map(|d| [d.join(name), d.join(format!("{name}.exe"))])
        .find(|p| is_executable(p))
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

// ----------------------------------------------------------------- options --

#[derive(Debug, Default)]
struct Opts {
    flags: Vec<&'static str>,
    values: Vec<(&'static str, String)>,
    words: Vec<String>,
}

/// One option: its long name, an optional short form, and whether it takes a value.
type Spec = (&'static str, &'static str, bool);

const NAMESPACE: Spec = ("--namespace", "-n", true);
const CONTEXT: Spec = ("--context", "", true);
const ALL: Spec = ("--all-namespaces", "-A", false);
const SELECTOR: Spec = ("--selector", "-l", true);
const JSON: Spec = ("--json", "", false);

impl Opts {
    fn parse(args: &[String], specs: &[Spec]) -> Result<Opts, String> {
        let mut o = Opts::default();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if !a.starts_with('-') {
                o.words.push(a.clone());
                continue;
            }
            let (name, inline) = match a.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
                _ => (a.as_str(), None),
            };
            let Some(&(long, _, takes)) = specs
                .iter()
                .find(|(l, s, _)| *l == name || (!s.is_empty() && *s == name))
            else {
                return Err(format!("unknown option '{a}' (try: kube help)"));
            };
            if takes {
                let v = inline
                    .or_else(|| it.next().cloned())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("{name} needs a value"))?;
                o.values.push((long, v));
            } else if inline.is_some() {
                return Err(format!("{name} takes no value"));
            } else {
                o.flags.push(long);
            }
        }
        Ok(o)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.contains(&flag)
    }

    fn get(&self, name: &str) -> Option<&str> {
        let found = self.values.iter().rev().find(|(n, _)| *n == name);
        found.map(|(_, v)| v.as_str())
    }

    /// The command's only positional argument, if any.
    fn word(&self, what: &str) -> Result<Option<&str>, String> {
        match &self.words[..] {
            [] => Ok(None),
            [w] => Ok(Some(w)),
            _ => Err(format!("only one {what} is allowed")),
        }
    }

    /// Point `cli` at the context and namespace that were asked for.
    fn scope(&self, mut cli: Cli) -> Result<Cli, String> {
        if self.has("--all-namespaces") && self.get("--namespace").is_some() {
            return Err("use either -n NAMESPACE or -A, not both".into());
        }
        for name in ["--context", "--namespace"] {
            if let Some(v) = self.get(name) {
                cli.global.extend(strings(&[name, v]));
            }
        }
        Ok(cli)
    }

    /// The pods in scope, narrowed by `-l`.
    fn pods(&self, cli: &Cli) -> Result<Vec<Value>, String> {
        let mut a = vec!["get", "pods", "-o", "json"];
        if self.has("--all-namespaces") {
            a.push("--all-namespaces");
        }
        if let Some(l) = self.get("--selector") {
            a.extend(["-l", l]);
        }
        cli.items(&a)
    }
}

// ----------------------------------------------------------------- helpers --

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn name_of(v: &Value) -> &str {
    text(&v["metadata"]["name"])
}

fn namespace_of(v: &Value) -> &str {
    text(&v["metadata"]["namespace"])
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Seconds since the epoch of a Kubernetes timestamp (`2026-01-31T10:20:30Z`, always UTC).
fn epoch(ts: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| ts.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    // days from civil: years start in March, so the leap day comes last
    let y = if m <= 2 { y - 1 } else { y };
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + doy - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

fn age(secs: i64) -> String {
    match secs.max(0) {
        s if s < 120 => format!("{s}s"),
        s if s < 2 * 3600 => format!("{}m", s / 60),
        s if s < 48 * 3600 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}

/// Rows of JSON objects as an array, or as a table of `columns` (header, cell).
type Column = (&'static str, fn(&Value) -> String);

fn show(rows: &[Value], columns: &[Column], as_json: bool) {
    if as_json {
        let s = serde_json::to_string_pretty(rows).unwrap_or_else(|_| "[]".into());
        emit(&(s + "\n"));
    } else if rows.is_empty() {
        emit("(none)\n");
    } else {
        let mut lines = vec![columns.iter().map(|c| c.0.to_string()).collect()];
        lines.extend(
            rows.iter()
                .map(|r| columns.iter().map(|c| (c.1)(r)).collect()),
        );
        emit(&table(&lines));
    }
}

fn table(lines: &[Vec<String>]) -> String {
    let columns = lines.first().map_or(0, Vec::len);
    let width = |i: usize| lines.iter().map(|l| l[i].chars().count()).max();
    let widths: Vec<usize> = (0..columns).filter_map(width).collect();
    let mut out = String::new();
    for l in lines {
        let cells: Vec<String> = l
            .iter()
            .zip(&widths)
            .map(|(c, w)| format!("{c:<w$}"))
            .collect();
        out.push_str(cells.join("  ").trim_end());
        out.push('\n');
    }
    out
}

/// A cell: strings as they are, numbers as text, null as `-`.
fn cell(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::String(s) if s.is_empty() => "-".into(),
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

fn age_cell(v: &Value) -> String {
    v.as_i64().map_or("-".into(), age)
}

/// True if any text or number in the row contains `filter`, ignoring case.
fn matches(row: &Value, filter: Option<&str>) -> bool {
    let Some(f) = filter.map(str::to_lowercase) else {
        return true;
    };
    row.as_object()
        .is_some_and(|m| m.values().any(|v| cell(v).to_lowercase().contains(&f)))
}

// -------------------------------------------------------------------- pods --

/// Why a container ended, in kubectl's words: its reason, else the signal or exit code.
fn ended(t: &Value) -> String {
    match (text(&t["reason"]), t["signal"].as_i64().unwrap_or(0)) {
        ("", 0) => format!("ExitCode:{}", t["exitCode"].as_i64().unwrap_or(0)),
        ("", s) => format!("Signal:{s}"),
        (r, _) => r.to_string(),
    }
}

/// An init container with `restartPolicy: Always` keeps running beside the others.
fn is_sidecar(pod: &Value, name: &str) -> bool {
    list(&pod["spec"]["initContainers"])
        .iter()
        .any(|c| text(&c["name"]) == name && c["restartPolicy"] == "Always")
}

fn condition<'a>(pod: &'a Value, kind: &str) -> Option<&'a Value> {
    list(&pod["status"]["conditions"])
        .iter()
        .find(|c| c["type"] == kind)
}

struct PodState {
    status: String,
    ready: usize,
    total: usize,
    restarts: i64,
}

/// The READY, STATUS and RESTARTS columns, worked out the way `kubectl get pods` does.
fn pod_state(pod: &Value) -> PodState {
    let st = &pod["status"];
    let inits = list(&st["initContainerStatuses"]);
    let sidecars = inits
        .iter()
        .filter(|c| is_sidecar(pod, text(&c["name"])))
        .count();
    let count = |c: &Value| c["restartCount"].as_i64().unwrap_or(0);
    let mut s = PodState {
        status: text(&st["phase"]).to_string(),
        ready: 0,
        total: list(&pod["spec"]["containers"]).len() + sidecars,
        restarts: 0,
    };
    if !text(&st["reason"]).is_empty() {
        s.status = text(&st["reason"]).to_string();
    }
    if condition(pod, "PodScheduled").is_some_and(|c| c["reason"] == "SchedulingGated") {
        s.status = "SchedulingGated".into();
    }
    let mut initializing = false;
    let (mut init_restarts, mut sidecar_restarts) = (0, 0);
    for (i, c) in inits.iter().enumerate() {
        let sidecar = is_sidecar(pod, text(&c["name"]));
        init_restarts += count(c);
        if sidecar {
            sidecar_restarts += count(c);
        }
        let (done, waiting) = (&c["state"]["terminated"], &c["state"]["waiting"]);
        if done["exitCode"] == 0 {
            continue;
        }
        if sidecar && c["started"] == true {
            s.ready += usize::from(c["ready"] == true);
            continue;
        }
        let why = text(&waiting["reason"]);
        s.status = if !done.is_null() {
            format!("Init:{}", ended(done))
        } else if !why.is_empty() && why != "PodInitializing" {
            format!("Init:{why}")
        } else {
            format!("Init:{i}/{}", list(&pod["spec"]["initContainers"]).len())
        };
        initializing = true;
        break;
    }
    s.restarts = init_restarts;
    if !initializing || condition(pod, "Initialized").is_some_and(|c| c["status"] == "True") {
        s.restarts = sidecar_restarts;
        let mut running = false;
        for c in list(&st["containerStatuses"]).iter().rev() {
            s.restarts += count(c);
            let (done, waiting) = (&c["state"]["terminated"], &c["state"]["waiting"]);
            if !text(&waiting["reason"]).is_empty() {
                s.status = text(&waiting["reason"]).to_string();
            } else if !done.is_null() {
                s.status = ended(done);
            } else if c["ready"] == true && !c["state"]["running"].is_null() {
                running = true;
                s.ready += 1;
            }
        }
        if s.status == "Completed" && running {
            let ready = condition(pod, "Ready").is_some_and(|c| c["status"] == "True");
            s.status = if ready { "Running" } else { "NotReady" }.into();
        }
    }
    if !pod["metadata"]["deletionTimestamp"].is_null() {
        let lost = st["reason"] == "NodeLost";
        s.status = if lost { "Unknown" } else { "Terminating" }.into();
    }
    s
}

impl PodState {
    fn healthy(&self) -> bool {
        match self.status.as_str() {
            "Running" => self.ready == self.total,
            "Completed" | "Succeeded" => true,
            _ => false,
        }
    }
}

fn pod_row(pod: &Value, s: &PodState) -> Value {
    let created = epoch(text(&pod["metadata"]["creationTimestamp"]));
    json!({
        "namespace": namespace_of(pod),
        "name": name_of(pod),
        "ready": format!("{}/{}", s.ready, s.total),
        "status": s.status,
        "restarts": s.restarts,
        "age_seconds": created.map(|c| now() - c),
        "node": text(&pod["spec"]["nodeName"]),
    })
}

fn cmd_pods(cli: Cli, args: &[String]) -> Result<i32, String> {
    let bad = ("--bad", "", false);
    let o = Opts::parse(args, &[NAMESPACE, CONTEXT, ALL, SELECTOR, JSON, bad])?;
    let filter = o.word("FILTER")?;
    let cli = o.scope(cli)?;
    let rows: Vec<Value> = o
        .pods(&cli)?
        .iter()
        .map(|p| (p, pod_state(p)))
        .filter(|(_, s)| !o.has("--bad") || !s.healthy())
        .map(|(p, s)| pod_row(p, &s))
        .filter(|r| matches(r, filter))
        .collect();
    let columns: [Column; 7] = [
        ("NAMESPACE", |r| cell(&r["namespace"])),
        ("NAME", |r| cell(&r["name"])),
        ("READY", |r| cell(&r["ready"])),
        ("STATUS", |r| cell(&r["status"])),
        ("RESTARTS", |r| cell(&r["restarts"])),
        ("AGE", |r| age_cell(&r["age_seconds"])),
        ("NODE", |r| cell(&r["node"])),
    ];
    show(&rows, &columns, o.has("--json"));
    Ok(0)
}

// ---------------------------------------------------------------- restarts --

/// One row per container of `pod` that restarted at least `min` times.
fn restart_rows(pod: &Value, min: i64) -> Vec<Value> {
    let st = &pod["status"];
    list(&st["initContainerStatuses"])
        .iter()
        .chain(list(&st["containerStatuses"]))
        .filter(|c| c["restartCount"].as_i64().unwrap_or(0) >= min)
        .map(|c| {
            let last = &c["lastState"]["terminated"];
            let at = text(&last["finishedAt"]);
            let reason = if last.is_null() {
                String::new()
            } else {
                ended(last)
            };
            json!({
                "namespace": namespace_of(pod),
                "pod": name_of(pod),
                "container": text(&c["name"]),
                "restarts": c["restartCount"],
                "reason": reason,
                "exit_code": last["exitCode"],
                "last_restart": if at.is_empty() { Value::Null } else { json!(at) },
                "seconds_ago": epoch(at).map(|t| now() - t),
                "status": pod_state(pod).status,
            })
        })
        .collect()
}

fn cmd_restarts(cli: Cli, args: &[String]) -> Result<i32, String> {
    let min = ("--min", "", true);
    let o = Opts::parse(args, &[NAMESPACE, CONTEXT, ALL, SELECTOR, JSON, min])?;
    let min = match o.get("--min") {
        None => 1,
        Some(v) => match v.parse::<i64>() {
            Ok(n) if n >= 1 => n,
            _ => return Err(format!("--min expects a number from 1, got '{v}'")),
        },
    };
    let filter = o.word("FILTER")?;
    let cli = o.scope(cli)?;
    let mut rows: Vec<Value> = o
        .pods(&cli)?
        .iter()
        .flat_map(|p| restart_rows(p, min))
        .filter(|r| matches(r, filter))
        .collect();
    rows.sort_by_key(|r| r["seconds_ago"].as_i64().unwrap_or(i64::MAX));
    let columns: [Column; 8] = [
        ("NAMESPACE", |r| cell(&r["namespace"])),
        ("POD", |r| cell(&r["pod"])),
        ("CONTAINER", |r| cell(&r["container"])),
        ("RESTARTS", |r| cell(&r["restarts"])),
        ("REASON", |r| cell(&r["reason"])),
        ("EXIT", |r| cell(&r["exit_code"])),
        ("LAST", |r| age_cell(&r["seconds_ago"])),
        ("NOW", |r| cell(&r["status"])),
    ];
    show(&rows, &columns, o.has("--json"));
    Ok(0)
}

// -------------------------------------------------------------------- logs --

/// The full kind for what people type before the slash, or None if it is not supported.
fn kind(word: &str) -> Option<&'static str> {
    Some(match word.to_lowercase().as_str() {
        "po" | "pod" | "pods" => "pod",
        "deploy" | "deployment" | "deployments" => "deployment",
        "sts" | "statefulset" | "statefulsets" => "statefulset",
        "ds" | "daemonset" | "daemonsets" => "daemonset",
        "rs" | "replicaset" | "replicasets" => "replicaset",
        "job" | "jobs" => "job",
        _ => return None,
    })
}

/// A workload's label selector in the form `kubectl -l` takes.
fn selector(spec: &Value) -> Option<String> {
    let sel = &spec["selector"];
    let mut parts: Vec<String> = Vec::new();
    if let Some(m) = sel["matchLabels"].as_object() {
        parts.extend(m.iter().map(|(k, v)| format!("{k}={}", text(v))));
    }
    for e in list(&sel["matchExpressions"]) {
        let key = text(&e["key"]);
        let values: Vec<&str> = list(&e["values"]).iter().map(text).collect();
        parts.push(match text(&e["operator"]) {
            "In" => format!("{key} in ({})", values.join(",")),
            "NotIn" => format!("{key} notin ({})", values.join(",")),
            "Exists" => key.to_string(),
            "DoesNotExist" => format!("!{key}"),
            _ => return None,
        });
    }
    // an empty selector would mean every pod in the namespace
    (!parts.is_empty()).then(|| parts.join(","))
}

/// The one pod called `name`, or whose name contains it.
fn find_pod<'a>(pods: &'a [Value], name: &str) -> Result<&'a Value, String> {
    let exact: Vec<&Value> = pods.iter().filter(|p| name_of(p) == name).collect();
    let found = if exact.is_empty() {
        pods.iter().filter(|p| name_of(p).contains(name)).collect()
    } else {
        exact
    };
    match found[..] {
        [] => Err(format!(
            "no pod matches '{name}' here (kube pods lists them; -A looks in every namespace)"
        )),
        [p] => Ok(p),
        _ => {
            let mut names: Vec<String> = found
                .iter()
                .take(10)
                .map(|p| format!("  {}/{}", namespace_of(p), name_of(p)))
                .collect();
            if found.len() > 10 {
                names.push("  ...".into());
            }
            Err(format!(
                "'{name}' matches {} pods; name one, or use deploy/NAME for all pods of a deployment:\n{}",
                found.len(),
                names.join("\n")
            ))
        }
    }
}

const ERROR_WORDS: [&str; 6] = ["error", "fatal", "panic", "exception", "fail", "critical"];

fn line_wanted(line: &str, grep: Option<&str>, errors: bool) -> bool {
    let low = line.to_lowercase();
    let found = grep.map_or(true, |g| low.contains(&g.to_lowercase()));
    found && (!errors || ERROR_WORDS.iter().any(|w| low.contains(w)))
}

fn cmd_logs(cli: Cli, args: &[String]) -> Result<i32, String> {
    let o = Opts::parse(
        args,
        &[
            NAMESPACE,
            CONTEXT,
            ALL,
            ("--container", "-c", true),
            ("--tail", "", true),
            ("--follow", "-f", false),
            ("--previous", "-p", false),
            ("--timestamps", "-t", false),
            ("--since", "", true),
            ("--grep", "", true),
            ("--errors", "", false),
        ],
    )?;
    let Some(name) = o.word("NAME")? else {
        return Err("usage: kube logs NAME [-c CONTAINER] [--tail N] [-f] [-p] [-t] [--since T] [--grep TEXT] [--errors]".into());
    };
    let tail = match o.get("--tail").unwrap_or("100") {
        "all" => "-1",
        v if v.parse::<u64>().is_ok() => v,
        v => return Err(format!("--tail expects a number or 'all', got '{v}'")),
    };
    let mut cli = o.scope(cli)?;
    let mut a = vec!["logs".to_string(), format!("--tail={tail}")];
    for f in ["--follow", "--previous", "--timestamps"] {
        if o.has(f) {
            a.push(f.into());
        }
    }
    if let Some(s) = o.get("--since") {
        a.push(format!("--since={s}"));
    }
    if let Some(c) = o.get("--container") {
        a.push(format!("--container={c}"));
    }

    let (kind, name) = split_kind(name)?;
    if matches!(kind, None | Some("pod")) {
        let pods = o.pods(&cli)?;
        let pod = match kind {
            Some(_) => pods
                .iter()
                .find(|p| name_of(p) == name)
                .ok_or_else(|| format!("no pod '{name}' here"))?,
            None => find_pod(&pods, name)?,
        };
        cli = cli.in_namespace(namespace_of(pod));
        let spec = &pod["spec"];
        let containers = list(&spec["containers"]).len() + list(&spec["initContainers"]).len();
        if o.get("--container").is_none() && containers > 1 {
            a.extend(strings(&["--all-containers", "--prefix"]));
        }
        a.push(name_of(pod).into());
    } else if let Some(kind) = kind {
        if o.has("--all-namespaces") {
            return Err(format!("-A cannot be used with {kind}/{name}; use -n"));
        }
        let w = cli.json(&["get", kind, name, "-o", "json"])?;
        let sel = selector(&w["spec"]).ok_or_else(|| format!("{kind}/{name} selects no pods"))?;
        cli = cli.in_namespace(namespace_of(&w));
        if o.get("--container").is_none() {
            a.push("--all-containers".into());
        }
        a.extend(strings(&["--prefix", "--max-log-requests=50"]));
        a.push(format!("--selector={sel}"));
    }
    if o.get("--grep").is_none() && !o.has("--errors") {
        return cli.inherit(&a);
    }
    filtered_logs(&cli, &a, o.get("--grep"), o.has("--errors"))
}

/// Containers' stdout and stderr both arrive on kubectl's stdout. Its own stderr
/// carries only its messages, which are shown whatever the filter is.
fn filtered_logs(
    cli: &Cli,
    args: &[String],
    grep: Option<&str>,
    errors: bool,
) -> Result<i32, String> {
    let mut child = cli
        .command(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", cli.path.display()))?;
    let mut reader = BufReader::new(child.stdout.take().ok_or("no output from kubectl")?);
    let mut out = std::io::stdout();
    let mut shown = 0usize;
    let mut buf = Vec::new();
    // by bytes, because a log line need not be valid UTF-8
    while reader.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
        if line_wanted(&String::from_utf8_lossy(&buf), grep, errors) {
            if out.write_all(&buf).and_then(|_| out.flush()).is_err() {
                // the reader (`| head`) has enough
                let _ = child.kill();
                let _ = child.wait();
                return Ok(0);
            }
            shown += 1;
        }
        buf.clear();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if shown == 0 && status.success() {
        eprintln!("kube: no matching lines");
    }
    Ok(status.code().unwrap_or(1))
}

/// `deploy/web` as (`deployment`, `web`); a plain name has no kind.
fn split_kind(word: &str) -> Result<(Option<&'static str>, &str), String> {
    match word.split_once('/') {
        None => Ok((None, word)),
        Some((k, n)) if !n.is_empty() && !n.contains('/') => match kind(k) {
            Some(k) => Ok((Some(k), n)),
            None => Err(format!(
                "'{k}' is not supported in '{word}' (use pod, deploy, sts, ds, rs or job)"
            )),
        },
        Some(_) => Err(format!("'{word}' is not TYPE/NAME")),
    }
}

// ----------------------------------------------------------------- restart --

/// Kinds with a pod template that `kubectl rollout restart` can roll.
const ROLLABLE: [&str; 3] = ["deployment", "statefulset", "daemonset"];

struct Target {
    kind: &'static str,
    name: String,
    namespace: String,
}

fn cmd_restart(cli: Cli, args: &[String]) -> Result<i32, String> {
    let o = Opts::parse(
        args,
        &[
            NAMESPACE,
            CONTEXT,
            ("--wait", "", false),
            ("--timeout", "", true),
            ("--dry-run", "", false),
        ],
    )?;
    if o.words.is_empty() {
        return Err(
            "usage: kube restart NAME... [-n NAMESPACE] [--wait] [--timeout T] [--dry-run]".into(),
        );
    }
    let cli = o.scope(cli)?;
    // resolve every name first, so a typo in the last one restarts nothing
    let mut workloads = None;
    let targets = o
        .words
        .iter()
        .map(|w| resolve(&cli, w, &mut workloads))
        .collect::<Result<Vec<Target>, String>>()?;
    let context = match o.get("--context") {
        Some(c) => c.to_string(),
        None => current_context(&cli),
    };
    let mut worst = 0;
    let mut waiting = Vec::new();
    for t in &targets {
        let id = format!("{}/{}", t.kind, t.name);
        let place = format!("namespace {}, context {context}", t.namespace);
        if o.has("--dry-run") {
            emit(&format!("would restart {id} ({place})\n"));
            continue;
        }
        emit(&format!("restarting {id} ({place})\n"));
        let cli = cli.in_namespace(&t.namespace);
        let rc = if t.kind == "pod" {
            cli.inherit(&strings(&["delete", "pod", &t.name]))?
        } else {
            cli.inherit(&strings(&["rollout", "restart", &id]))?
        };
        if rc != 0 {
            worst = rc;
            continue;
        }
        fire("kube:restarted", &[&id, &t.namespace]);
        if t.kind != "pod" {
            waiting.push((cli, id));
        }
    }
    if o.has("--wait") {
        let timeout = format!("--timeout={}", o.get("--timeout").unwrap_or("5m"));
        for (cli, id) in &waiting {
            let rc = cli.inherit(&strings(&["rollout", "status", id, &timeout]))?;
            worst = if rc == 0 { worst } else { rc };
        }
    }
    Ok(worst)
}

/// Find what to restart. `workloads` caches the listing used for names without a type.
fn resolve(cli: &Cli, word: &str, workloads: &mut Option<Vec<Value>>) -> Result<Target, String> {
    let target = |kind, v: &Value| Target {
        kind,
        name: name_of(v).to_string(),
        namespace: namespace_of(v).to_string(),
    };
    match split_kind(word)? {
        (Some("pod"), name) => {
            let pod = cli.json(&["get", "pod", name, "-o", "json"])?;
            // these controllers replace a deleted pod; a Job would count it as a failure
            let replaced = list(&pod["metadata"]["ownerReferences"]).iter().any(|r| {
                r["controller"] == true
                    && matches!(
                        text(&r["kind"]),
                        "ReplicaSet" | "StatefulSet" | "DaemonSet" | "ReplicationController"
                    )
            });
            if !replaced {
                return Err(format!(
                    "pod/{name} is not kept running by a deployment, statefulset or daemonset: restarting means deleting it, and nothing would recreate it"
                ));
            }
            Ok(target("pod", &pod))
        }
        (Some(k), name) if ROLLABLE.contains(&k) => {
            Ok(target(k, &cli.json(&["get", k, name, "-o", "json"])?))
        }
        (Some(k), _) => Err(format!(
            "a {k} cannot be restarted (use deploy, sts, ds or pod)"
        )),
        (None, name) => {
            if workloads.is_none() {
                *workloads = Some(cli.items(&[
                    "get",
                    "deployments,statefulsets,daemonsets",
                    "-o",
                    "json",
                ])?);
            }
            let found: Vec<Target> = workloads
                .iter()
                .flatten()
                .filter(|v| name_of(v) == name)
                .filter_map(|v| Some(target(kind(text(&v["kind"]))?, v)))
                .collect();
            match &found[..] {
                [_] => Ok(found.into_iter().next().expect("one element")),
                [] => {
                    let pods = cli.items(&["get", "pods", "-o", "json"])?;
                    Err(if pods.iter().any(|p| name_of(p) == name) {
                        format!(
                            "'{name}' is a pod; to replace just that one: kube restart pod/{name}"
                        )
                    } else {
                        format!("no workload '{name}' here (deployment, statefulset or daemonset)")
                    })
                }
                many => {
                    let ids: Vec<String> = many
                        .iter()
                        .map(|t| format!("{}/{}", t.kind, t.name))
                        .collect();
                    Err(format!("'{name}' is ambiguous: use {}", ids.join(" or ")))
                }
            }
        }
    }
}

// ---------------------------------------------------------------- contexts --

fn current_context(cli: &Cli) -> String {
    let config = cli.json(&["config", "view", "-o", "json"]);
    let name = config.map(|c| text(&c["current-context"]).to_string());
    name.ok()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "(none)".into())
}

fn cmd_contexts(cli: Cli, args: &[String]) -> Result<i32, String> {
    let o = Opts::parse(args, &[JSON])?;
    let filter = o.word("FILTER")?;
    let config = cli.json(&["config", "view", "-o", "json"])?;
    let rows: Vec<Value> = list(&config["contexts"])
        .iter()
        .map(|c| {
            json!({
                "name": c["name"],
                "cluster": c["context"]["cluster"],
                "namespace": c["context"]["namespace"].as_str().unwrap_or("default"),
                "current": c["name"] == config["current-context"],
            })
        })
        .filter(|r| matches(r, filter))
        .collect();
    let columns: [Column; 4] = [
        ("", |r| if r["current"] == true { "*" } else { "" }.into()),
        ("NAME", |r| cell(&r["name"])),
        ("CLUSTER", |r| cell(&r["cluster"])),
        ("NAMESPACE", |r| cell(&r["namespace"])),
    ];
    show(&rows, &columns, o.has("--json"));
    Ok(0)
}

// -------------------------------------------------------------------- info --

/// `info kubernetes`: key=value facts about the current context and namespace.
fn info() -> i32 {
    let Ok(mut cli) = Cli::detect() else {
        println!("cli=none");
        return 0;
    };
    println!("cli={}", cli.path.display());
    println!("context={}", current_context(&cli));
    // `info` should not hang on a cluster behind a VPN that is down
    cli.global.push("--request-timeout=3s".into());
    match cli.items(&["get", "pods", "-o", "json"]) {
        Ok(pods) => {
            let states: Vec<PodState> = pods.iter().map(pod_state).collect();
            println!("pods={}", states.len());
            println!(
                "not_ready={}",
                states.iter().filter(|s| !s.healthy()).count()
            );
            println!(
                "restarts={}",
                states.iter().map(|s| s.restarts).sum::<i64>()
            );
        }
        Err(_) => println!("cluster=unreachable"),
    }
    0
}

// ------------------------------------------------------------------- tests --

#[cfg(test)]
mod tests {
    use super::*;

    fn state(status: Value) -> (String, String, i64) {
        let pod = json!({
            "metadata": {},
            "spec": {
                "initContainers": [{"name": "mesh", "restartPolicy": "Always"}, {"name": "migrate"}],
                "containers": [{"name": "app"}],
            },
            "status": status,
        });
        let s = pod_state(&pod);
        (s.status, format!("{}/{}", s.ready, s.total), s.restarts)
    }

    #[test]
    fn epochs() {
        assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch("2000-02-29T12:00:00Z"), Some(951_825_600));
        assert_eq!(epoch("2026-12-24T14:30:32Z"), Some(1_798_122_632));
        assert_eq!(epoch(""), None);
        assert_eq!(epoch("not a timestamp at all"), None);
    }

    #[test]
    fn ages() {
        assert_eq!(
            (age(-5), age(119), age(120), age(7200), age(200_000)),
            (
                "0s".into(),
                "119s".into(),
                "2m".into(),
                "2h".into(),
                "2d".into()
            )
        );
    }

    #[test]
    fn a_pod_stuck_in_an_init_container() {
        let mesh = json!({"name": "mesh", "ready": true, "started": true, "restartCount": 1, "state": {"running": {}}});
        let s = state(json!({"phase": "Pending", "initContainerStatuses": [mesh,
            {"name": "migrate", "restartCount": 4, "state": {"waiting": {"reason": "CrashLoopBackOff"}}}]}));
        assert_eq!(s, ("Init:CrashLoopBackOff".into(), "1/2".into(), 5));
        let s = state(json!({"phase": "Pending", "initContainerStatuses": [mesh,
            {"name": "migrate", "restartCount": 0, "state": {"running": {}}}]}));
        assert_eq!(s.0, "Init:1/2");
        let s = state(json!({"phase": "Failed", "initContainerStatuses": [mesh,
            {"name": "migrate", "restartCount": 0, "state": {"terminated": {"exitCode": 3}}}]}));
        assert_eq!(s.0, "Init:ExitCode:3");
    }

    #[test]
    fn a_running_pod_counts_its_sidecar() {
        let s = state(json!({"phase": "Running",
            "initContainerStatuses": [
                {"name": "mesh", "ready": true, "started": true, "restartCount": 1, "state": {"running": {}}},
                {"name": "migrate", "restartCount": 4, "state": {"terminated": {"exitCode": 0, "reason": "Completed"}}}],
            "containerStatuses": [{"name": "app", "ready": true, "restartCount": 2, "state": {"running": {}}}]}));
        assert_eq!(s, ("Running".into(), "2/2".into(), 3));
    }

    #[test]
    fn terminating_and_evicted_pods() {
        let evicted = json!({"status": {"phase": "Failed", "reason": "Evicted"}});
        assert_eq!(pod_state(&evicted).status, "Evicted");
        let going = json!({"metadata": {"deletionTimestamp": "2026-01-01T00:00:00Z"}, "status": {"phase": "Running"}});
        assert_eq!(pod_state(&going).status, "Terminating");
        assert!(!pod_state(&going).healthy());
    }

    #[test]
    fn selectors() {
        let s = json!({"selector": {"matchLabels": {"app": "web"}, "matchExpressions": [
            {"key": "tier", "operator": "NotIn", "values": ["x", "y"]},
            {"key": "live", "operator": "Exists"}, {"key": "old", "operator": "DoesNotExist"}]}});
        assert_eq!(selector(&s).unwrap(), "app=web,tier notin (x,y),live,!old");
        assert_eq!(selector(&json!({"selector": {}})), None);
        assert_eq!(selector(&json!({})), None);
    }

    #[test]
    fn options() {
        let specs = [NAMESPACE, ALL];
        let parse = |a: &[&str]| Opts::parse(&strings(a), &specs);
        let o = parse(&["web", "-n", "a", "--namespace=b", "-A"]).unwrap();
        assert_eq!(o.get("--namespace"), Some("b"));
        assert!(o.has("--all-namespaces") && o.words == ["web"]);
        assert!(parse(&["-n"]).unwrap_err().contains("needs a value"));
        assert!(parse(&["-A=1"]).is_err() && parse(&["--all-namespaces=1"]).is_err());
    }

    #[test]
    fn a_new_namespace_replaces_the_old_one() {
        let cli = Cli {
            path: "kubectl".into(),
            global: strings(&["--context", "c", "--namespace", "old"]),
        };
        assert_eq!(
            cli.in_namespace("new").global,
            ["--context", "c", "--namespace", "new"]
        );
    }

    #[test]
    fn log_filter() {
        assert!(line_wanted("connecting to DB", Some("Db"), false));
        assert!(!line_wanted("hello", Some("db"), false));
        assert!(line_wanted("FATAL: boom", None, true));
        assert!(!line_wanted("FATAL: boom", Some("db"), true));
    }
}
