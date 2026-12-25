//! Making, listing, pruning and describing archives.
use crate::db::Db;
use crate::job::*;
use crate::sha256;
use crate::util::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `NAME-YYYYMMDD-HHMMSS[-N].tar.gz` belongs to job NAME (and not to a job NAME-x).
pub fn is_archive_of(job: &str, file: &str) -> bool {
    let Some(rest) = file.strip_prefix(job).and_then(|r| r.strip_prefix('-')) else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".tar.gz") else {
        return false;
    };
    let b = rest.as_bytes();
    b.len() >= 15
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'-'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && (b.len() == 15
            || (b[15] == b'-' && b.len() > 16 && b[16..].iter().all(u8::is_ascii_digit)))
}

/// Archives of a job, oldest first.
pub fn list(job: &Job) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(job.dest_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_archive_of(&job.name, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

pub fn manifest_path(archive: &Path) -> PathBuf {
    let mut s = archive.as_os_str().to_os_string();
    s.push(".manifest");
    PathBuf::from(s)
}

#[derive(Debug, Default)]
pub struct Manifest {
    pub job: String,
    pub created: u64,
    pub sha256: String,
    pub size: u64,
    pub paths: Vec<String>,
    /// (kind, label, file name in the archive's db/ directory)
    pub dbs: Vec<(String, String, String)>,
}

impl Manifest {
    pub fn read(archive: &Path) -> Result<Manifest, String> {
        let p = manifest_path(archive);
        let t = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        let mut m = Manifest::default();
        for l in t.lines() {
            let Some((k, v)) = l.split_once('=') else {
                continue;
            };
            match k {
                "job" => m.job = v.into(),
                "created" => m.created = v.parse().unwrap_or(0),
                "sha256" => m.sha256 = v.into(),
                "size" => m.size = v.parse().unwrap_or(0),
                "path" => m.paths.push(v.into()),
                "db" => {
                    let mut it = v.splitn(3, '|');
                    if let (Some(a), Some(b), Some(c)) = (it.next(), it.next(), it.next()) {
                        m.dbs.push((a.into(), b.into(), c.into()));
                    }
                }
                _ => {}
            }
        }
        if m.sha256.is_empty() {
            return Err(format!("{}: no sha256 recorded", p.display()));
        }
        Ok(m)
    }

    fn write(&self, archive: &Path) -> Result<(), String> {
        let mut s = format!(
            "job={}\ncreated={}\nsha256={}\nsize={}\n",
            self.job, self.created, self.sha256, self.size
        );
        for p in &self.paths {
            s += &format!("path={p}\n");
        }
        for (a, b, c) in &self.dbs {
            s += &format!("db={a}|{b}|{c}\n");
        }
        fs::write(manifest_path(archive), s).map_err(|e| e.to_string())
    }
}

pub struct Made {
    pub archive: PathBuf,
    pub size: u64,
    pub dumps: Vec<(String, u64)>,
}

/// Create one archive for `job` (files via tar, database dumps under `db/`).
pub fn make(job: &Job) -> Result<Made, String> {
    let dest = job.dest_dir();
    fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    for p in &job.paths {
        if fs::symlink_metadata(p).is_err() {
            return Err(format!("path does not exist: {p}"));
        }
    }
    let t = now();
    let mut name = format!("{}-{}", job.name, stamp(t));
    let mut n = 1;
    while dest.join(format!("{name}.tar.gz")).exists() {
        n += 1;
        name = format!("{}-{}-{n}", job.name, stamp(t));
    }
    let final_path = dest.join(format!("{name}.tar.gz"));

    let work = Scratch::new(&dest, "staging")?;
    let dbdir = work.0.join("db");
    let mut dumps = Vec::new();
    let mut mdbs = Vec::new();
    if !job.dbs.is_empty() {
        fs::create_dir_all(&dbdir).map_err(|e| e.to_string())?;
    }
    for spec in &job.dbs {
        let db = Db::parse(spec)?;
        let file = db.file_name();
        let bytes = db.dump(&job.env, &dbdir.join(&file))?;
        dumps.push((file.clone(), bytes));
        mdbs.push((db.kind().to_string(), db.label(), file));
    }

    let tar = work.0.join("archive.tar");
    let mut created = false;
    if !job.paths.is_empty() {
        let mut c = Command::new("tar");
        c.arg("-cf").arg(&tar);
        for e in &job.excludes {
            c.arg(format!("--exclude={e}"));
        }
        c.arg("-C").arg("/");
        for p in &job.paths {
            c.arg(p.trim_start_matches('/'));
        }
        run(&mut c)?;
        created = true;
    }
    if !job.dbs.is_empty() {
        let mut c = Command::new("tar");
        c.arg(if created { "-rf" } else { "-cf" })
            .arg(&tar)
            .arg("-C")
            .arg(&work.0)
            .arg("db");
        run(&mut c)?;
    }
    let gz = work.0.join("archive.tar.gz");
    run(Command::new("sh")
        .arg("-c")
        .arg("gzip -n -c \"$1\" > \"$2\"")
        .arg("sh")
        .arg(&tar)
        .arg(&gz))?;
    fs::rename(&gz, &final_path).map_err(|e| format!("{}: {e}", final_path.display()))?;

    let sha = sha256::hex_file(&final_path).map_err(|e| e.to_string())?;
    let size = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
    Manifest {
        job: job.name.clone(),
        created: t,
        sha256: sha,
        size,
        paths: job.paths.clone(),
        dbs: mdbs,
    }
    .write(&final_path)?;
    Ok(Made {
        archive: final_path,
        size,
        dumps,
    })
}

/// Delete all but the newest `job.keep` archives (and their manifests).
pub fn prune(job: &Job) -> Vec<PathBuf> {
    let all = list(job);
    let drop = all.len().saturating_sub(job.keep.max(1));
    let mut gone = Vec::new();
    for a in &all[..drop] {
        if fs::remove_file(a).is_ok() {
            let _ = fs::remove_file(manifest_path(a));
            gone.push(a.clone());
        }
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_names() {
        assert!(is_archive_of("a", "a-20260101-120000.tar.gz"));
        assert!(is_archive_of("a", "a-20260101-120000-2.tar.gz"));
        assert!(!is_archive_of("a", "a-b-20260101-120000.tar.gz"));
        assert!(!is_archive_of("a-b", "a-20260101-120000.tar.gz"));
        assert!(!is_archive_of("a", "a-20260101-120000.tar.gz.manifest"));
    }
}
