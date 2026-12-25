//! Restore tests: prove an archive can actually be restored.
use crate::archive::*;
use crate::db::Db;
use crate::job::*;
use crate::sha256;
use crate::util::*;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub failures: Vec<String>,
}

impl Report {
    fn ok(&mut self, s: String) {
        self.lines.push(format!("  ok    {s}"));
    }
    fn fail(&mut self, s: String) {
        self.lines.push(format!("  FAIL  {s}"));
        self.failures.push(s);
    }
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }
}

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        match fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => walk(&p, out),
            Ok(m) if m.is_file() => out.push(p),
            _ => {}
        }
    }
}

/// Test one archive: checksum, extraction, file comparison, database restores
/// and the job's own `verify` command.
pub fn test(job: &Job, archive: &Path) -> Report {
    let mut r = Report::default();
    let man = match Manifest::read(archive) {
        Ok(m) => m,
        Err(e) => {
            r.fail(e);
            return r;
        }
    };
    match sha256::hex_file(archive) {
        Ok(h) if h == man.sha256 => r.ok(format!("checksum matches ({})", &h[..12])),
        Ok(_) => {
            r.fail("checksum differs from the manifest: the archive changed or is corrupt".into());
            return r;
        }
        Err(e) => {
            r.fail(format!("cannot read archive: {e}"));
            return r;
        }
    }
    let base = job.dest_dir();
    let work = match Scratch::new(&base, "restore-test") {
        Ok(w) => w,
        Err(e) => {
            r.fail(e);
            return r;
        }
    };
    let out = work.0.join("out");
    let _ = fs::create_dir_all(&out);
    if let Err(e) = run(Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(&out))
    {
        r.fail(format!("extraction failed: {e}"));
        return r;
    }
    r.ok("extracted".into());

    // Files: compare with the live copy where it cannot have changed legitimately.
    let mut files = Vec::new();
    walk(&out, &mut files);
    let (mut same, mut changed_since, mut gone, mut bad) = (0, 0, 0, 0);
    let dbroot = out.join("db");
    for f in files.iter().filter(|f| !f.starts_with(&dbroot)) {
        let rel = f.strip_prefix(&out).unwrap();
        let live = Path::new("/").join(rel);
        let Ok(lm) = fs::metadata(&live) else {
            gone += 1;
            continue;
        };
        let mtime = lm
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if mtime > man.created {
            changed_since += 1;
            continue;
        }
        match (sha256::hex_file(f), sha256::hex_file(&live)) {
            (Ok(a), Ok(b)) if a == b => same += 1,
            _ => {
                bad += 1;
                r.fail(format!(
                    "restored file differs from the original: {}",
                    live.display()
                ));
            }
        }
    }
    if !man.paths.is_empty() {
        let n = files.len() - files.iter().filter(|f| f.starts_with(&dbroot)).count();
        if n == 0 {
            r.fail("archive holds no files".into());
        } else if bad == 0 {
            r.ok(format!("{n} files restored; {same} identical to the live copy, {changed_since} changed since, {gone} gone since"));
        }
    }

    // Databases.
    for (kind, label, file) in &man.dbs {
        let dump = dbroot.join(file);
        if !dump.is_file() {
            r.fail(format!(
                "{kind} {label}: dump {file} missing from the archive"
            ));
            continue;
        }
        let spec = job
            .dbs
            .iter()
            .filter_map(|s| Db::parse(s).ok())
            .find(|d| d.kind() == kind && d.label() == *label);
        let Some(db) = spec else {
            r.fail(format!("{kind} {label}: no longer defined in the job"));
            continue;
        };
        match db.restore_check(&dump, &job.env, &work.0) {
            Ok(m) => r.ok(format!("{kind} {label}: {m}")),
            Err(e) => r.fail(format!("{kind} {label}: {e}")),
        }
    }

    // The job's own check.
    if let Some(cmd) = &job.verify {
        let mut c = Command::new("sh");
        c.arg("-c")
            .arg(cmd)
            .env("BACKUP_RESTORE_DIR", &out)
            .env("BACKUP_DUMP_DIR", &dbroot)
            .env("BACKUP_JOB", &job.name)
            .env("BACKUP_ARCHIVE", archive);
        for (k, v) in &job.env {
            c.env(k, v);
        }
        match run(&mut c) {
            Ok(_) => r.ok("verify command succeeded".into()),
            Err(e) => r.fail(format!("verify command: {e}")),
        }
    }
    r
}

/// Extract an archive into an empty directory; returns the restore hints.
pub fn restore(job: &Job, archive: &Path, to: &Path) -> Result<Vec<String>, String> {
    if to.exists()
        && fs::read_dir(to)
            .map(|mut d| d.next().is_some())
            .unwrap_or(true)
    {
        return Err(format!(
            "{} is not an empty directory; restore never overwrites",
            to.display()
        ));
    }
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let man = Manifest::read(archive)?;
    let h = sha256::hex_file(archive).map_err(|e| e.to_string())?;
    if h != man.sha256 {
        return Err("checksum differs from the manifest; refusing to restore".into());
    }
    run(Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(to))?;
    let mut hints = Vec::new();
    for (kind, label, file) in &man.dbs {
        let p = to.join("db").join(file);
        let h = match kind.as_str() {
            "sqlite" => format!("sqlite3 NEW.db < {}", p.display()),
            "postgres" => format!("createdb {label} && psql -d {label} -f {}", p.display()),
            "mysql" => format!("mysql {label} < {}", p.display()),
            "mongo" => format!("mongorestore --gzip --archive={}", p.display()),
            _ => format!("(custom dump) {}", p.display()),
        };
        hints.push(format!("{kind} {label}: {h}"));
    }
    let _ = job;
    Ok(hints)
}
