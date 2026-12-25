//! Job definitions (`<home>/backup/jobs/NAME.job`) and per-job state.
use crate::util::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Job {
    pub name: String,
    pub paths: Vec<String>,
    pub excludes: Vec<String>,
    pub dbs: Vec<String>,
    pub env: Vec<(String, String)>,
    pub dest: Option<String>,
    pub keep: usize,
    pub schedule: Option<String>,
    pub verify: Option<String>,
    pub on_success: Option<String>,
    pub on_failure: Option<String>,
    pub test_after: bool,
}

pub fn jobs_dir() -> PathBuf {
    root().join("jobs")
}
pub fn job_path(name: &str) -> PathBuf {
    jobs_dir().join(format!("{name}.job"))
}
pub fn state_path(name: &str) -> PathBuf {
    root().join("state").join(format!("{name}.state"))
}

impl Job {
    pub fn dest_dir(&self) -> PathBuf {
        match &self.dest {
            Some(d) => PathBuf::from(d),
            None => root().join("archives").join(&self.name),
        }
    }

    pub fn parse(name: &str, text: &str) -> Result<Job, String> {
        let mut j = Job {
            name: name.to_string(),
            keep: 7,
            ..Job::default()
        };
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (k, v) = line
                .split_once('=')
                .ok_or(format!("{name}.job line {}: expected key = value", i + 1))?;
            let (k, v) = (k.trim(), v.trim().to_string());
            match k {
                "path" => j.paths.push(v),
                "exclude" => j.excludes.push(v),
                "db" => j.dbs.push(v),
                "env" => {
                    let (a, b) = v
                        .split_once('=')
                        .ok_or(format!("{name}.job line {}: env needs KEY=VALUE", i + 1))?;
                    j.env.push((a.trim().to_string(), b.to_string()));
                }
                "dest" => j.dest = Some(v),
                "keep" => {
                    j.keep = v
                        .parse()
                        .map_err(|_| format!("{name}.job line {}: keep must be a number", i + 1))?
                }
                "schedule" => j.schedule = Some(v),
                "verify" => j.verify = Some(v),
                "on_success" => j.on_success = Some(v),
                "on_failure" => j.on_failure = Some(v),
                "test_after" => j.test_after = matches!(v.as_str(), "yes" | "true" | "1"),
                _ => return Err(format!("{name}.job line {}: unknown key '{k}'", i + 1)),
            }
        }
        j.validate()?;
        Ok(j)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !valid_name(&self.name) {
            return Err(format!("invalid job name '{}'", self.name));
        }
        if self.paths.is_empty() && self.dbs.is_empty() {
            return Err(format!(
                "job '{}' has nothing to back up (add path = or db =)",
                self.name
            ));
        }
        for p in &self.paths {
            if !p.starts_with('/') {
                return Err(format!("path must be absolute: {p}"));
            }
        }
        for d in &self.dbs {
            crate::db::Db::parse(d)?;
        }
        if let Some(s) = &self.schedule {
            interval(s)?;
        }
        Ok(())
    }

    pub fn render(&self) -> String {
        let mut s = format!("# IntentShell backup job '{}'\n", self.name);
        for p in &self.paths {
            s += &format!("path = {p}\n");
        }
        for e in &self.excludes {
            s += &format!("exclude = {e}\n");
        }
        for d in &self.dbs {
            s += &format!("db = {d}\n");
        }
        for (k, v) in &self.env {
            s += &format!("env = {k}={v}\n");
        }
        if let Some(d) = &self.dest {
            s += &format!("dest = {d}\n");
        }
        s += &format!("keep = {}\n", self.keep);
        for (k, v) in [
            ("schedule", &self.schedule),
            ("verify", &self.verify),
            ("on_success", &self.on_success),
            ("on_failure", &self.on_failure),
        ] {
            if let Some(v) = v {
                s += &format!("{k} = {v}\n");
            }
        }
        if self.test_after {
            s += "test_after = yes\n";
        }
        s
    }

    pub fn load(name: &str) -> Result<Job, String> {
        let p = job_path(name);
        let t = fs::read_to_string(&p)
            .map_err(|_| format!("no such job '{name}' (see: backup list)"))?;
        Job::parse(name, &t)
    }

    pub fn save(&self) -> Result<(), String> {
        self.validate()?;
        let p = job_path(&self.name);
        fs::create_dir_all(jobs_dir()).map_err(|e| e.to_string())?;
        fs::write(&p, self.render()).map_err(|e| format!("{}: {e}", p.display()))?;
        restrict(&p);
        Ok(())
    }
}

/// Job files may hold passwords: owner only.
fn restrict(p: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
}

pub fn all_names() -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(jobs_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_suffix(".job")
                .map(str::to_string)
        })
        .collect();
    v.sort();
    v
}

/// `hourly`, `daily`, `weekly`, `every 30m|6h|2d` (or `every30m`) in seconds.
pub fn interval(s: &str) -> Result<u64, String> {
    let t = s.trim();
    match t {
        "hourly" => return Ok(3600),
        "daily" => return Ok(86400),
        "weekly" => return Ok(7 * 86400),
        _ => {}
    }
    let bad = || format!("bad schedule '{s}' (use hourly, daily, weekly or every N m|h|d)");
    let r = t.strip_prefix("every").ok_or_else(bad)?.trim();
    let (num, unit) = r.split_at(r.len().saturating_sub(1));
    let n: u64 = num.trim().parse().map_err(|_| bad())?;
    let m = match unit {
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return Err(bad()),
    };
    if n == 0 {
        return Err(bad());
    }
    Ok(n * m)
}

#[derive(Debug, Default, Clone)]
pub struct State(pub BTreeMap<String, String>);

impl State {
    pub fn load(name: &str) -> State {
        let mut m = BTreeMap::new();
        for l in fs::read_to_string(state_path(name))
            .unwrap_or_default()
            .lines()
        {
            if let Some((k, v)) = l.split_once('=') {
                m.insert(k.to_string(), v.to_string());
            }
        }
        State(m)
    }
    pub fn save(&self, name: &str) {
        let p = state_path(name);
        if let Some(d) = p.parent() {
            let _ = fs::create_dir_all(d);
        }
        let s: String = self
            .0
            .iter()
            .map(|(k, v)| format!("{k}={}\n", v.replace('\n', " ")))
            .collect();
        let _ = fs::write(p, s);
    }
    pub fn get(&self, k: &str) -> &str {
        self.0.get(k).map(String::as_str).unwrap_or("")
    }
    pub fn num(&self, k: &str) -> Option<u64> {
        self.get(k).parse().ok()
    }
    pub fn set(&mut self, k: &str, v: impl ToString) {
        self.0.insert(k.to_string(), v.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_and_render_roundtrip() {
        let t = "path = /etc\nexclude = *.tmp\ndb = sqlite:/x/a.db\nenv = A=b=c\nkeep = 3\nschedule = every 6h\ntest_after = yes\n";
        let j = Job::parse("n", t).unwrap();
        assert_eq!(j.env, vec![("A".into(), "b=c".into())]);
        assert_eq!(Job::parse("n", &j.render()).unwrap(), j);
    }
    #[test]
    fn rejects_bad_jobs() {
        assert!(Job::parse("n", "keep = 2\n").is_err());
        assert!(Job::parse("n", "path = rel\n").is_err());
        assert!(Job::parse("n", "path = /a\nbogus = 1\n").is_err());
        assert!(Job::parse("n", "path = /a\nschedule = sometimes\n").is_err());
        assert!(Job::parse("n", "db = oracle:x\n").is_err());
    }
    #[test]
    fn intervals() {
        assert_eq!(interval("every 30m").unwrap(), 1800);
        assert_eq!(interval("every2d").unwrap(), 172800);
        assert!(interval("every 0h").is_err());
    }
}
