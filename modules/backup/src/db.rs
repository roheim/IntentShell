//! Database dumps and restore checks. Passwords travel in the environment
//! (`env = PGPASSWORD=...` in the job), never in a command line, except
//! MongoDB's `MONGO_URI`, which mongodump only accepts as an argument.
use crate::util::*;
use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq)]
pub enum Db {
    Sqlite(String),
    Postgres(String),
    Mysql(String),
    Mongo(String),
    /// A command whose stdout is the dump: `cmd:LABEL=COMMAND`.
    Cmd(String, String),
}

impl Db {
    pub fn parse(s: &str) -> Result<Db, String> {
        let (kind, rest) = s.split_once(':').ok_or(format!("bad db '{s}' (use sqlite:PATH, postgres:NAME, mysql:NAME, mongo:NAME or cmd:LABEL=COMMAND)"))?;
        if rest.is_empty() {
            return Err(format!("bad db '{s}': nothing after '{kind}:'"));
        }
        match kind {
            "sqlite" if rest.starts_with('/') => Ok(Db::Sqlite(rest.into())),
            "sqlite" => Err(format!("sqlite path must be absolute: {rest}")),
            "postgres" | "mysql" | "mongo" => {
                if !valid_name(rest) {
                    return Err(format!("bad database name '{rest}'"));
                }
                Ok(match kind {
                    "postgres" => Db::Postgres(rest.into()),
                    "mysql" => Db::Mysql(rest.into()),
                    _ => Db::Mongo(rest.into()),
                })
            }
            "cmd" => {
                let (l, c) = rest.split_once('=').ok_or("cmd: needs LABEL=COMMAND")?;
                if !valid_name(l) || c.trim().is_empty() {
                    return Err(format!("bad cmd db '{s}'"));
                }
                Ok(Db::Cmd(l.into(), c.trim().into()))
            }
            _ => Err(format!("unknown database kind '{kind}'")),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Db::Sqlite(_) => "sqlite",
            Db::Postgres(_) => "postgres",
            Db::Mysql(_) => "mysql",
            Db::Mongo(_) => "mongo",
            Db::Cmd(..) => "cmd",
        }
    }

    pub fn label(&self) -> String {
        match self {
            Db::Sqlite(p) => Path::new(p)
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or("sqlite".into()),
            Db::Postgres(n) | Db::Mysql(n) | Db::Mongo(n) => n.clone(),
            Db::Cmd(l, _) => l.clone(),
        }
    }

    pub fn file_name(&self) -> String {
        let ext = match self {
            Db::Sqlite(_) | Db::Postgres(_) | Db::Mysql(_) => "sql",
            Db::Mongo(_) => "archive.gz",
            Db::Cmd(..) => "dump",
        };
        format!("{}.{}.{ext}", self.kind(), self.label())
    }

    /// Dump into `out`; the dump must be non-empty.
    pub fn dump(&self, env: &[(String, String)], out: &Path) -> Result<u64, String> {
        let mut c = match self {
            Db::Sqlite(p) => {
                need("sqlite3")?;
                if !Path::new(p).is_file() {
                    return Err(format!("sqlite database not found: {p}"));
                }
                let mut c = Command::new("sqlite3");
                c.arg(p).arg(".dump");
                c
            }
            Db::Postgres(n) => {
                need("pg_dump")?;
                let mut c = Command::new("pg_dump");
                c.args(["--no-password", "--clean", "--if-exists", n]);
                c
            }
            Db::Mysql(n) => {
                need("mysqldump")?;
                let mut c = Command::new("mysqldump");
                c.args(["--single-transaction", "--routines", n]);
                c
            }
            Db::Mongo(n) => {
                need("mongodump")?;
                let mut c = Command::new("mongodump");
                if let Some((_, u)) = env.iter().find(|(k, _)| k == "MONGO_URI") {
                    c.arg(format!("--uri={u}"));
                }
                c.args(["--db", n])
                    .arg(format!("--archive={}", out.display()))
                    .arg("--gzip");
                apply(&mut c, env);
                let o = c
                    .stdin(Stdio::null())
                    .output()
                    .map_err(|e| format!("mongodump: {e}"))?;
                let log = String::from_utf8_lossy(&o.stderr);
                if !o.status.success() {
                    return Err(format!(
                        "{} dump failed ({}): {}",
                        self.label(),
                        o.status,
                        last_lines(log.trim(), 5)
                    ));
                }
                // mongodump succeeds with an empty archive for a database that is not there
                if !log.contains("done dumping") {
                    return Err(format!(
                        "{}: nothing was dumped (no such database, or it has no collections)",
                        self.label()
                    ));
                }
                return nonempty(out);
            }
            Db::Cmd(_, sh) => {
                let mut c = Command::new("sh");
                c.arg("-c").arg(sh);
                c
            }
        };
        apply(&mut c, env);
        let f = File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
        let o = c
            .stdin(Stdio::null())
            .stdout(f)
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!(
                "{} dump failed ({}): {}",
                self.label(),
                o.status,
                last_lines(String::from_utf8_lossy(&o.stderr).trim(), 5)
            ));
        }
        nonempty(out)
    }

    /// Prove the dump can be restored. Returns what was actually done:
    /// "restored into a scratch database" or a weaker "structure only" note.
    pub fn restore_check(
        &self,
        dump: &Path,
        env: &[(String, String)],
        work: &Path,
    ) -> Result<String, String> {
        match self {
            Db::Sqlite(_) => {
                need("sqlite3")?;
                let scratch = work.join("restore-check.sqlite");
                let f = File::open(dump).map_err(|e| e.to_string())?;
                let o = Command::new("sqlite3")
                    .arg(&scratch)
                    .stdin(f)
                    .output()
                    .map_err(|e| e.to_string())?;
                if !o.status.success() {
                    return Err(format!(
                        "restore failed: {}",
                        String::from_utf8_lossy(&o.stderr).trim()
                    ));
                }
                let ok = run(Command::new("sqlite3")
                    .arg(&scratch)
                    .arg("PRAGMA integrity_check;"))?;
                if ok.trim() != "ok" {
                    return Err(format!("integrity_check: {}", ok.trim()));
                }
                let n = run(Command::new("sqlite3")
                    .arg(&scratch)
                    .arg("SELECT count(*) FROM sqlite_master WHERE type='table';"))?;
                Ok(format!(
                    "restored into a scratch database, integrity ok, {} tables",
                    n.trim()
                ))
            }
            Db::Postgres(_) => {
                let scratch = format!("ish_restore_test_{}", std::process::id());
                if have("createdb") && have("psql") && have("dropdb") && {
                    let mut c = Command::new("createdb");
                    c.arg("--no-password").arg(&scratch);
                    apply(&mut c, env);
                    run(&mut c).is_ok()
                } {
                    let mut c = Command::new("psql");
                    c.args([
                        "--no-password",
                        "-v",
                        "ON_ERROR_STOP=1",
                        "-q",
                        "-d",
                        &scratch,
                        "-f",
                    ])
                    .arg(dump);
                    c.stdout(Stdio::null());
                    apply(&mut c, env);
                    let r = run(&mut c);
                    let mut d = Command::new("dropdb");
                    d.arg("--no-password").arg(&scratch);
                    apply(&mut d, env);
                    let _ = run(&mut d);
                    r.map(|_| "restored into a scratch database".to_string())
                } else {
                    contains(dump, "PostgreSQL database dump")
                        .map(|_| "structure only (no server to restore into)".into())
                }
            }
            Db::Mysql(_) => {
                let scratch = format!("ish_restore_test_{}", std::process::id());
                let mysql = |args: &[&str], stdin: Option<&Path>| {
                    let mut c = Command::new("mysql");
                    c.args(args);
                    apply(&mut c, env);
                    match stdin {
                        Some(p) => c.stdin(File::open(p).map_err(|e| e.to_string())?),
                        None => c.stdin(Stdio::null()),
                    };
                    let o = c.output().map_err(|e| e.to_string())?;
                    if o.status.success() {
                        Ok(())
                    } else {
                        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
                    }
                };
                if have("mysql")
                    && mysql(&["-e", &format!("CREATE DATABASE `{scratch}`")], None).is_ok()
                {
                    let r = mysql(&[&scratch], Some(dump));
                    let _ = mysql(&["-e", &format!("DROP DATABASE `{scratch}`")], None);
                    r.map(|_| "restored into a scratch database".to_string())
                } else {
                    contains(dump, "Dump")
                        .map(|_| "structure only (no server to restore into)".into())
                }
            }
            Db::Mongo(_) => {
                if have("mongorestore") {
                    let mut c = Command::new("mongorestore");
                    c.args(["--dryRun", "--gzip", "--quiet"])
                        .arg(format!("--archive={}", dump.display()));
                    apply(&mut c, env);
                    run(&mut c).map(|_| "mongorestore --dryRun read the whole archive".to_string())
                } else {
                    run(Command::new("gzip").arg("-t").arg(dump))
                        .map(|_| "structure only (gzip stream intact)".into())
                }
            }
            Db::Cmd(..) => nonempty(dump).map(|n| format!("non-empty ({})", size(n))),
        }
    }
}

fn need(t: &str) -> Result<(), String> {
    if have(t) {
        Ok(())
    } else {
        Err(format!("{t} not found in PATH"))
    }
}

fn apply(c: &mut Command, env: &[(String, String)]) {
    for (k, v) in env {
        c.env(k, v);
    }
}

fn nonempty(p: &Path) -> Result<u64, String> {
    let n = std::fs::metadata(p)
        .map(|m| m.len())
        .map_err(|e| format!("{}: {e}", p.display()))?;
    if n == 0 {
        Err(format!("{} is empty", p.display()))
    } else {
        Ok(n)
    }
}

fn contains(p: &Path, needle: &str) -> Result<(), String> {
    let t = std::fs::read(p).map_err(|e| e.to_string())?;
    if String::from_utf8_lossy(&t).contains(needle) {
        Ok(())
    } else {
        Err(format!("dump does not look like a {needle}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_kinds() {
        assert_eq!(
            Db::parse("sqlite:/a/b.db").unwrap().file_name(),
            "sqlite.b.db.sql"
        );
        assert_eq!(
            Db::parse("cmd:x=echo hi").unwrap(),
            Db::Cmd("x".into(), "echo hi".into())
        );
        assert!(Db::parse("postgres:a b").is_err());
        assert!(Db::parse("sqlite:rel.db").is_err());
        assert!(Db::parse("nothing").is_err());
    }
}
