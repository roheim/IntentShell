//! Walking a directory tree: space used on the disk, one drive only, hard
//! links counted once, and symbolic links never followed.

use std::collections::HashSet;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(unix)]
fn ids(m: &Metadata) -> (u64, u64, u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (m.dev(), m.ino(), m.nlink(), m.blocks() * 512)
}

#[cfg(not(unix))]
fn ids(m: &Metadata) -> (u64, u64, u64, u64) {
    (0, 0, 1, m.len())
}

pub struct Walk {
    device: u64,
    linked: HashSet<u64>,
    /// Directories that could not be opened.
    pub unreadable: usize,
}

impl Walk {
    pub fn new(root: &Path) -> Result<Walk, String> {
        let m = std::fs::metadata(root).map_err(|e| format!("{}: {e}", root.display()))?;
        Ok(Walk {
            device: ids(&m).0,
            linked: HashSet::new(),
            unreadable: 0,
        })
    }

    /// Entries of `dir` on this drive, with the space each one itself takes.
    fn entries(&mut self, dir: &Path) -> Vec<(PathBuf, Metadata, u64)> {
        let Ok(rd) = std::fs::read_dir(dir) else {
            self.unreadable += 1;
            return vec![];
        };
        let mut v = vec![];
        for e in rd.flatten() {
            let Ok(m) = e.path().symlink_metadata() else {
                continue;
            };
            let (dev, ino, links, bytes) = ids(&m);
            if dev != self.device {
                continue;
            }
            let again = !m.is_dir() && links > 1 && !self.linked.insert(ino);
            v.push((e.path(), m, if again { 0 } else { bytes }));
        }
        v
    }

    /// Call `f` with every file below `dir`. Uses its own stack, so a very
    /// deep tree cannot overflow the thread's.
    pub fn files(&mut self, dir: &Path, f: &mut dyn FnMut(&Path, &Metadata, u64)) {
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for (p, m, bytes) in self.entries(&d) {
                if m.is_dir() {
                    todo.push(p);
                } else if m.is_file() {
                    f(&p, &m, bytes);
                }
            }
        }
    }

    /// Call `f` with every directory below `dir`; it returns whether to go in.
    pub fn dirs(&mut self, dir: &Path, f: &mut dyn FnMut(&Path) -> bool) {
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for (p, m, _) in self.entries(&d) {
                if m.is_dir() && f(&p) {
                    todo.push(p);
                }
            }
        }
    }

    /// Everything below `dir`, itself included, and the newest change in it.
    fn total(&mut self, dir: &Path) -> (u64, SystemTime) {
        let (mut sum, mut newest) = (0, SystemTime::UNIX_EPOCH);
        if let Ok(m) = dir.symlink_metadata() {
            sum += ids(&m).3;
            newest = m.modified().unwrap_or(newest);
        }
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for (p, m, bytes) in self.entries(&d) {
                sum += bytes;
                newest = newest.max(m.modified().unwrap_or(newest));
                if m.is_dir() {
                    todo.push(p);
                }
            }
        }
        (sum, newest)
    }

    /// What is directly in `dir`, each with everything below it, biggest first.
    pub fn children(&mut self, dir: &Path) -> Vec<(PathBuf, u64)> {
        let mut v: Vec<(PathBuf, u64)> = self
            .entries(dir)
            .into_iter()
            .map(|(p, m, bytes)| {
                let size = if m.is_dir() { self.total(&p).0 } else { bytes };
                (p, size)
            })
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }
}

pub fn size_and_newest(dir: &Path) -> (u64, SystemTime) {
    match Walk::new(dir) {
        Ok(mut w) => w.total(dir),
        Err(_) => (0, SystemTime::UNIX_EPOCH),
    }
}

/// Space used by what is inside `dir`; 0 when it does not exist or is empty.
pub fn size_of(dir: &Path) -> u64 {
    match Walk::new(dir) {
        Ok(mut w) => w.children(dir).iter().map(|c| c.1).sum(),
        Err(_) => 0,
    }
}
