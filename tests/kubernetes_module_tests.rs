//! The native Kubernetes module (`kube`), tested against a fake `kubectl` script
//! so nothing depends on a cluster being reachable.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

/// Logs its arguments, then answers like `kubectl -o json` would. The namespace,
/// context and other global flags come first, so the verb is searched for.
const FAKE: &str = r#"#!/bin/sh
echo "$@" >> "$FAKE_LOG"
if [ -n "$FAKE_DOWN" ]; then echo "The connection to the server was refused" >&2; exit 1; fi
WEB='{"metadata":{"name":"web-7d4b9-abcde","namespace":"shop","creationTimestamp":"2020-01-01T00:00:00Z","ownerReferences":[{"kind":"ReplicaSet","name":"web-7d4b9","controller":true}]},
 "spec":{"nodeName":"node1","containers":[{"name":"app","image":"shop/web:2"},{"name":"proxy","image":"envoy"}]},
 "status":{"phase":"Running","containerStatuses":[
  {"name":"app","ready":false,"restartCount":7,"state":{"waiting":{"reason":"CrashLoopBackOff"}},"lastState":{"terminated":{"reason":"OOMKilled","exitCode":137,"finishedAt":"2020-01-02T00:00:00Z"}}},
  {"name":"proxy","ready":true,"restartCount":0,"state":{"running":{}}}]}}'
DB='{"metadata":{"name":"db-0","namespace":"shop","creationTimestamp":"2020-01-01T00:00:00Z","ownerReferences":[{"kind":"StatefulSet","name":"db","controller":true}]},
 "spec":{"nodeName":"node2","containers":[{"name":"pg","image":"postgres:16"}]},
 "status":{"phase":"Running","containerStatuses":[{"name":"pg","ready":true,"restartCount":0,"state":{"running":{}}}]}}'
BARE='{"metadata":{"name":"debug","namespace":"shop","creationTimestamp":"2020-01-01T00:00:00Z"},
 "spec":{"nodeName":"node2","containers":[{"name":"sh","image":"busybox"}]},
 "status":{"phase":"Succeeded","containerStatuses":[{"name":"sh","ready":false,"restartCount":0,"state":{"terminated":{"reason":"Completed","exitCode":0}}}]}}'
case " $* " in
  *" version "*) echo '{"clientVersion":{"gitVersion":"v1.99.0"}}' ;;
  *" config view "*) echo '{"current-context":"prod","contexts":[{"name":"prod","context":{"cluster":"c1","namespace":"shop"}},{"name":"dev","context":{"cluster":"c2"}}]}' ;;
  *" get pods "*) echo "{\"items\":[$WEB,$DB,$BARE]}" ;;
  *" get deployment web "*)
    echo '{"kind":"Deployment","metadata":{"name":"web","namespace":"shop"},"spec":{"selector":{"matchLabels":{"app":"web"},"matchExpressions":[{"key":"tier","operator":"In","values":["a","b"]}]}}}' ;;
  *" get pod "*) case "$*" in *debug*) echo "$BARE" ;; *) echo "$DB" ;; esac ;;
  *" get deployments,statefulsets,daemonsets "*)
    echo '{"items":[
     {"kind":"Deployment","metadata":{"name":"web","namespace":"shop"},"spec":{"selector":{"matchLabels":{"app":"web"},"matchExpressions":[{"key":"tier","operator":"In","values":["a","b"]}]}}},
     {"kind":"StatefulSet","metadata":{"name":"db","namespace":"shop"},"spec":{"selector":{"matchLabels":{"app":"db"}}}},
     {"kind":"Deployment","metadata":{"name":"twin","namespace":"shop"},"spec":{"selector":{"matchLabels":{"app":"t1"}}}},
     {"kind":"DaemonSet","metadata":{"name":"twin","namespace":"shop"},"spec":{"selector":{"matchLabels":{"app":"t2"}}}}]}' ;;
  *" logs "*) printf 'starting\nERROR: db down\nbad byte \377 ok\nok\n'; echo 'pod is going away' >&2 ;;
  *" rollout "*|*" delete "*) echo "done: $*" ;;
esac
"#;

struct Env {
    home: PathBuf,
    cli: PathBuf,
    log: PathBuf,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn setup(tag: &str) -> Env {
    let d = std::env::temp_dir().join(format!("ish-kube-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let m = d.join("modules/kubernetes");
    std::fs::create_dir_all(&m).unwrap();
    // A link, not a copy: running a just-copied binary can fail with "Text file busy".
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_ish-module-kubernetes"),
        m.join("module.bin"),
    )
    .unwrap();
    let cli = d.join("fake-kubectl");
    std::fs::write(&cli, FAKE).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    Env {
        log: d.join("calls.log"),
        home: d,
        cli,
    }
}

fn kube_env(env: &Env, script: &str, extra: &[(&str, &str)]) -> (String, i32) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ish"));
    c.arg("-c")
        .arg(format!("module load kubernetes\n{script}"))
        .env("INTENTSHELL_HOME", &env.home)
        .env("KUBE_CLI", &env.cli)
        .env("FAKE_LOG", &env.log)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null());
    for (k, v) in extra {
        c.env(k, v);
    }
    let out = c.output().unwrap();
    (
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
        out.status.code().unwrap_or(-1),
    )
}

fn kube(env: &Env, script: &str) -> String {
    kube_env(env, script, &[]).0
}

fn calls(env: &Env) -> String {
    std::fs::read_to_string(&env.log).unwrap_or_default()
}

/// True if the fake was asked to change anything.
fn changed(env: &Env) -> bool {
    calls(env)
        .lines()
        .any(|l| l.contains("rollout") || l.contains("delete"))
}

#[test]
fn pods_show_the_same_status_as_kubectl() {
    let e = setup("pods");
    let out = kube(&e, "module info kubernetes\nkube pods");
    assert!(out.contains("commands:  kube"), "{out}");
    let web = out.lines().find(|l| l.contains("web-7d4b9")).unwrap();
    assert!(
        web.contains("1/2") && web.contains("CrashLoopBackOff") && web.contains(" 7 "),
        "{web}"
    );
    let bare = out.lines().find(|l| l.contains("debug")).unwrap();
    assert!(bare.contains("0/1") && bare.contains("Completed"), "{bare}");
}

#[test]
fn pods_bad_leaves_out_healthy_and_finished_pods() {
    let e = setup("bad");
    let out = kube(&e, "kube pods --bad");
    assert!(out.contains("web-7d4b9-abcde"), "{out}");
    assert!(!out.contains("db-0") && !out.contains("debug"), "{out}");
}

#[test]
fn pods_pass_scope_flags_and_filter() {
    let e = setup("scope");
    let out = kube(
        &e,
        "kube pods -n shop --context dev -l app=x DB\nkube pods -A",
    );
    let c = calls(&e);
    assert!(
        c.contains("--context dev --namespace shop get pods -o json -l app=x"),
        "{c}"
    );
    assert!(c.contains("get pods -o json --all-namespaces"), "{c}");
    assert!(out.contains("db-0"), "{out}");
}

#[test]
fn pods_json_has_numbers_that_where_can_compare() {
    let e = setup("json");
    let out = kube(&e, "kube pods --json | where restarts > 3");
    assert!(
        out.contains("web-7d4b9-abcde") && !out.contains("db-0"),
        "{out}"
    );
    assert!(kube(&e, "kube pods --json").contains("\"restarts\": 7"));
}

#[test]
fn restarts_say_why_a_container_last_stopped() {
    let e = setup("restarts");
    let out = kube(&e, "kube restarts");
    let l = out.lines().find(|l| l.contains("web-7d4b9")).unwrap();
    assert!(
        l.contains("app") && l.contains("OOMKilled") && l.contains("137"),
        "{l}"
    );
    assert!(
        !out.contains("db-0") && !out.contains("proxy"),
        "never restarted: {out}"
    );
    let out = kube(&e, "kube restarts --min 8");
    assert!(out.contains("(none)"), "{out}");
}

#[test]
fn logs_take_part_of_a_pod_name_and_every_container() {
    let e = setup("logs");
    let out = kube(&e, "kube logs web-7d");
    assert!(
        out.contains("starting") && out.contains("ERROR: db down"),
        "{out}"
    );
    let c = calls(&e);
    assert!(
        c.contains("--namespace shop logs --tail=100 --all-containers --prefix web-7d4b9-abcde"),
        "{c}"
    );
}

#[test]
fn logs_filter_keeps_kubectl_messages_and_odd_bytes() {
    let e = setup("logfilter");
    let out = kube(&e, "kube logs db-0 --errors --tail 20 --previous");
    assert!(
        out.contains("ERROR: db down") && out.contains("pod is going away"),
        "{out}"
    );
    assert!(!out.contains("starting"), "{out}");
    assert!(
        calls(&e).contains("logs --tail=20 --previous db-0"),
        "{}",
        calls(&e)
    );
    let out = kube(&e, "kube logs db-0 --grep OK");
    assert!(
        out.lines().any(|l| l == "ok") && out.contains("bad byte"),
        "{out}"
    );
}

#[test]
fn logs_of_a_workload_cover_all_its_pods() {
    let e = setup("logwl");
    kube(&e, "kube logs deploy/web -c app");
    let c = calls(&e);
    assert!(
        c.contains("logs --tail=100 --container=app --prefix --max-log-requests=50 --selector=app=web,tier in (a,b)"),
        "{c}"
    );
}

#[test]
fn logs_refuse_an_ambiguous_name() {
    let e = setup("ambig");
    let (out, rc) = kube_env(&e, "kube logs b", &[]);
    assert_eq!(rc, 1, "{out}");
    assert!(
        out.contains("matches 3 pods") && out.contains("db-0"),
        "{out}"
    );
    assert!(!calls(&e).contains(" logs "), "{}", calls(&e));
}

#[test]
fn restart_rolls_a_workload_and_fires_an_event() {
    let e = setup("restart");
    let out = kube(
        &e,
        "fn note(w, ns)\n  echo \"hooked $w $ns\"\nend\nhook add kube:restarted note\nkube restart web db --wait",
    );
    let c = calls(&e);
    assert!(
        c.contains("--namespace shop rollout restart deployment/web"),
        "{c}"
    );
    assert!(c.contains("rollout restart statefulset/db"), "{c}");
    assert!(c.contains("rollout status deployment/web"), "{c}");
    assert!(
        out.contains("hooked deployment/web shop") && out.contains("hooked statefulset/db shop"),
        "{out}"
    );
    assert!(
        out.contains("context prod"),
        "says which cluster it touches: {out}"
    );
}

#[test]
fn restart_dry_run_changes_nothing() {
    let e = setup("dry");
    let out = kube(&e, "kube restart web --dry-run");
    assert!(
        out.contains("would restart deployment/web") && out.contains("shop"),
        "{out}"
    );
    assert!(!changed(&e), "{}", calls(&e));
}

#[test]
fn restart_checks_every_name_before_restarting_any() {
    let e = setup("allornone");
    let (out, rc) = kube_env(&e, "kube restart web nope", &[]);
    assert_eq!(rc, 1);
    assert!(out.contains("no workload 'nope'"), "{out}");
    let (out, _) = kube_env(&e, "kube restart twin", &[]);
    assert!(
        out.contains("deployment/twin") && out.contains("daemonset/twin"),
        "{out}"
    );
    assert!(!changed(&e), "{}", calls(&e));
}

#[test]
fn restart_replaces_a_managed_pod_but_never_a_bare_one() {
    let e = setup("pod");
    let (out, rc) = kube_env(&e, "kube restart pod/debug", &[]);
    assert_eq!(rc, 1);
    assert!(out.contains("nothing would recreate it"), "{out}");
    let out = kube(&e, "kube restart db-0");
    assert!(
        out.contains("pod/db-0"),
        "points to the explicit form: {out}"
    );
    assert!(!changed(&e), "{}", calls(&e));
    kube(&e, "kube restart pod/db-0");
    assert!(
        calls(&e).contains("--namespace shop delete pod db-0"),
        "{}",
        calls(&e)
    );
}

#[test]
fn contexts_and_info_provider() {
    let e = setup("ctx");
    let out = kube(&e, "kube contexts\ninfo kubernetes");
    let prod = out.lines().find(|l| l.contains("prod")).unwrap();
    assert!(prod.contains('*') && prod.contains("shop"), "{out}");
    assert!(
        out.contains("not_ready") && out.contains("restarts"),
        "{out}"
    );
}

#[test]
fn unreachable_cluster_and_missing_cli_are_reported() {
    let e = setup("down");
    let (out, rc) = kube_env(&e, "kube pods", &[("FAKE_DOWN", "1")]);
    assert_eq!(rc, 1);
    assert!(out.contains("kube: The connection to the server"), "{out}");
    let (out, _) = kube_env(&e, "info kubernetes", &[("FAKE_DOWN", "1")]);
    assert!(out.contains("unreachable"), "{out}");
    let (out, rc) = kube_env(&e, "kube pods", &[("KUBE_CLI", "no-such-cli-xyz")]);
    assert_eq!(rc, 127);
    assert!(
        out.contains("KUBE_CLI=no-such-cli-xyz was not found"),
        "{out}"
    );
}

#[test]
fn settings_work_as_plain_shell_variables() {
    let e = setup("vars");
    let out = kube(&e, "KUBE_CLI=other-cli-xyz\nkube pods");
    assert!(out.contains("KUBE_CLI=other-cli-xyz"), "{out}");
}

#[test]
fn mistakes_get_usage() {
    let e = setup("usage");
    let out = kube(
        &e,
        "kube restart\nkube logs\nkube bogus\nkube pods --nope\nkube help",
    );
    assert!(
        out.contains("usage: kube restart") && out.contains("usage: kube logs"),
        "{out}"
    );
    assert!(
        out.contains("unknown command 'bogus'") && out.contains("unknown option '--nope'"),
        "{out}"
    );
    assert!(out.contains("kube pods"), "{out}");
}
