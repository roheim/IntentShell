//! System information providers: the data behind the `info` builtin.
//!
//! A provider is a named source of `key=value` facts. Built-in providers
//! (`os`, `cpu`, `memory`, `load`, `uptime`, `procs`, `disk`, plus
//! `disks`, `cpuperf`, `diskio`, `network`, `thermal`, `battery`, `services`,
//! `updates`, `logins`, `containers`, `gpu`) read the
//! platform through `crate::sysinfo`. Modules can add their own with
//! `info register NAME FUNCTION`: the function prints `key=value` lines and
//! those become the provider's facts. Rust code can call [`get`] directly.
//!
//! Conventions: keys ending in `_bytes` are integer byte counts, keys ending
//! in `_pct` are percentages, `_per_sec` are rates measured over a short sample
//! (`INTENTSHELL_INFO_SAMPLE_MS`, default 250), `_c` degrees Celsius.

use crate::shell::Shell;
use crate::sysinfo::{self, Kv};
use crate::table::{format_bytes, Table};
use crate::{sysextra, sysperf};

pub const BUILTIN: &[(&str, &str)] = &[
    ("os", "operating system, kernel, architecture, hostname"),
    ("cpu", "logical CPU count, model, load as a percentage"),
    ("memory", "RAM and swap totals and usage"),
    ("load", "1, 5 and 15 minute load averages (Linux, macOS)"),
    ("uptime", "time since boot"),
    ("procs", "process count and the busiest process"),
    ("disk", "usage of the root file system"),
    ("disks", "space on every mounted file system, in bytes"),
    (
        "cpuperf",
        "CPU utilisation in total and per core, clock speed",
    ),
    ("diskio", "disk throughput, IOPS, latency and busy time"),
    (
        "network",
        "interfaces, addresses, traffic rates, listening ports",
    ),
    ("thermal", "temperatures and fan speeds"),
    ("battery", "charge, state and health of the battery"),
    ("services", "failed or stopped system services"),
    ("updates", "pending package updates and reboot required"),
    ("logins", "signed-in users and failed login attempts"),
    (
        "containers",
        "running Docker or Podman containers and their usage",
    ),
    ("gpu", "GPU load and memory"),
];

#[derive(Debug, Clone)]
pub struct ProviderEntry {
    pub command: String,
    pub owner: Option<String>,
}

pub fn is_builtin(name: &str) -> bool {
    BUILTIN.iter().any(|(n, _)| *n == name)
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Collect every fact of one provider.
pub fn collect(shell: &mut Shell, name: &str) -> Result<Kv, String> {
    match name {
        "os" => sysinfo::os_facts(),
        "cpu" => sysinfo::cpu_facts(),
        "memory" => sysinfo::memory_facts(),
        "load" => sysinfo::load_facts(),
        "uptime" => sysinfo::uptime_facts(),
        "procs" => sysinfo::proc_facts(),
        "disk" => sysinfo::disk_facts(),
        "disks" => sysperf::disks_facts(),
        "cpuperf" => sysperf::cpuperf_facts(),
        "diskio" => sysperf::diskio_facts(),
        "network" => sysextra::network_facts(),
        "thermal" => sysextra::thermal_facts(),
        "battery" => sysextra::battery_facts(),
        "services" => sysextra::services_facts(),
        "updates" => sysextra::updates_facts(),
        "logins" => sysextra::logins_facts(),
        "containers" => sysextra::containers_facts(),
        "gpu" => sysextra::gpu_facts(),
        _ => {
            let entry =
                shell.providers.get(name).cloned().ok_or_else(|| {
                    format!("unknown provider '{name}' (run `info` to list them)")
                })?;
            let text = crate::exec::capture_command_output(shell, &entry.command);
            Ok(sysinfo::parse_kv_lines(&text))
        }
    }
}

/// One fact by `provider.key`, e.g. `get(shell, "memory.used_pct")`.
pub fn get(shell: &mut Shell, path: &str) -> Result<String, String> {
    let (provider, key) = path
        .split_once('.')
        .ok_or_else(|| format!("'{path}' is not PROVIDER.KEY"))?;
    let facts = collect(shell, provider)?;
    facts
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .ok_or_else(|| format!("provider '{provider}' has no key '{key}'"))
}

pub fn register(shell: &mut Shell, name: &str, command: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err(format!(
            "invalid provider name '{name}' (lowercase letters, digits, - and _)"
        ));
    }
    if is_builtin(name) {
        return Err(format!(
            "'{name}' is a built-in provider and cannot be replaced"
        ));
    }
    let owner = shell.current_module.clone();
    shell.providers.insert(
        name.to_string(),
        ProviderEntry {
            command: command.to_string(),
            owner,
        },
    );
    Ok(())
}

pub fn remove_owned_by(shell: &mut Shell, owner: &str) {
    shell
        .providers
        .retain(|_, p| p.owner.as_deref() != Some(owner));
}

fn json_value(v: &str) -> serde_json::Value {
    if let Ok(i) = v.parse::<i64>() {
        return serde_json::Value::from(i);
    }
    if let Ok(f) = v.parse::<f64>() {
        if let Some(n) = serde_json::Number::from_f64(f) {
            return serde_json::Value::Number(n);
        }
    }
    serde_json::Value::String(v.to_string())
}

fn facts_json(facts: &Kv) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for (k, v) in facts {
        m.insert(k.clone(), json_value(v));
    }
    serde_json::Value::Object(m)
}

fn display_value(k: &str, v: &str) -> String {
    if k.ends_with("_bytes") {
        if let Ok(n) = v.parse::<u64>() {
            return format_bytes(n);
        }
    }
    if k.ends_with("_bytes_per_sec") {
        if let Ok(n) = v.parse::<u64>() {
            return format!("{}/s", format_bytes(n));
        }
    }
    if k.ends_with("_pct") {
        return format!("{v}%");
    }
    v.to_string()
}

fn provider_names(shell: &Shell) -> Vec<String> {
    let mut names: Vec<String> = BUILTIN.iter().map(|(n, _)| n.to_string()).collect();
    let mut custom: Vec<String> = shell.providers.keys().cloned().collect();
    custom.sort();
    names.extend(custom);
    names
}

const USAGE: &str =
    "usage: info [NAME | NAME.KEY | all | register NAME COMMAND | unregister NAME] [--json]";

pub fn cmd(shell: &mut Shell, args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let rest: Vec<&str> = args
        .iter()
        .filter(|a| *a != "--json")
        .map(|s| s.as_str())
        .collect();
    match rest.as_slice() {
        [] => {
            let mut tbl = Table::new(vec!["Provider", "Source", "Description"]);
            for (n, d) in BUILTIN {
                tbl.add_row(vec![n.to_string(), "built-in".to_string(), d.to_string()]);
            }
            let mut custom: Vec<_> = shell.providers.iter().collect();
            custom.sort_by(|a, b| a.0.cmp(b.0));
            for (n, p) in custom {
                let src = p
                    .owner
                    .as_ref()
                    .map(|o| format!("module {o}"))
                    .unwrap_or_else(|| "user".to_string());
                tbl.add_row(vec![n.clone(), src, format!("runs `{}`", p.command)]);
            }
            if json {
                outln!(
                    "{}",
                    serde_json::to_string_pretty(&tbl.to_json()).unwrap_or_default()
                );
            } else {
                out!("{}", tbl.render());
            }
            0
        }
        ["register", name, command] => match register(shell, name, command) {
            Ok(()) => 0,
            Err(e) => {
                errln!("intentshell: info: {e}");
                1
            }
        },
        ["unregister", name] => {
            if shell.providers.remove(*name).is_some() {
                0
            } else {
                errln!("intentshell: info: no registered provider '{name}'");
                1
            }
        }
        ["all"] => {
            let mut all = serde_json::Map::new();
            let mut tbl = Table::new(vec!["Provider", "Key", "Value"]);
            for name in provider_names(shell) {
                match collect(shell, &name) {
                    Ok(facts) => {
                        for (k, v) in &facts {
                            tbl.add_row(vec![name.clone(), k.clone(), display_value(k, v)]);
                        }
                        all.insert(name, facts_json(&facts));
                    }
                    Err(e) => {
                        if !json {
                            errln!("intentshell: info: {name}: {e}");
                        }
                    }
                }
            }
            if json {
                outln!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::Value::Object(all))
                        .unwrap_or_default()
                );
            } else {
                out!("{}", tbl.render());
            }
            0
        }
        [target] if target.contains('.') => match get(shell, target) {
            Ok(v) => {
                if json {
                    outln!("{}", json_value(&v));
                } else {
                    outln!("{v}");
                }
                0
            }
            Err(e) => {
                errln!("intentshell: info: {e}");
                1
            }
        },
        [name] => match collect(shell, name) {
            Ok(facts) => {
                if json {
                    outln!(
                        "{}",
                        serde_json::to_string_pretty(&facts_json(&facts)).unwrap_or_default()
                    );
                } else {
                    let mut tbl = Table::new(vec!["Key", "Value"]);
                    for (k, v) in &facts {
                        tbl.add_row(vec![k.clone(), display_value(k, v)]);
                    }
                    out!("{}", tbl.render());
                }
                0
            }
            Err(e) => {
                errln!("intentshell: info: {e}");
                1
            }
        },
        _ => {
            errln!("intentshell: info: {USAGE}");
            2
        }
    }
}
