use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::sys;
use serde::{Deserialize, Serialize};

use crate::history::now_unix;
use crate::sha256::sha256_hex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub kind: EntryKind,
    pub existed: bool,
    pub sha256: Option<String>,
    pub mode: Option<u32>,
    pub size: u64,
    pub symlink_target: Option<String>,
    /// For mv/cp tracking: original destination vs source
    pub created_path: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transaction {
    pub id: String,
    pub timestamp: u64,
    pub kind: TxKind,
    pub label: String,
    pub cwd: String,
    pub command: String,
    pub entries: Vec<FileEntry>,
    pub undone: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TxKind {
    Auto,
    Snapshot,
    Undo,
}

#[derive(Debug, Clone)]
pub struct SnapshotStore {
    pub root: PathBuf,
    pub blobs_dir: PathBuf,
    pub tx_dir: PathBuf,
}

impl SnapshotStore {
    pub fn new(root: PathBuf) -> Self {
        let blobs_dir = root.join("blobs");
        let tx_dir = root.join("tx");
        Self {
            root,
            blobs_dir,
            tx_dir,
        }
    }

    fn ensure_dirs(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.blobs_dir)?;
        fs::create_dir_all(&self.tx_dir)?;
        Ok(())
    }

    pub fn store_blob(&self, data: &[u8]) -> std::io::Result<String> {
        self.ensure_dirs()?;
        let hash = sha256_hex(data);
        let prefix = &hash[..2];
        let dir = self.blobs_dir.join(prefix);
        fs::create_dir_all(&dir)?;
        let blob_path = dir.join(&hash);
        if !blob_path.exists() {
            fs::write(&blob_path, data)?;
        }
        Ok(hash)
    }

    pub fn load_blob(&self, hash: &str) -> std::io::Result<Vec<u8>> {
        let prefix = &hash[..2.min(hash.len())];
        fs::read(self.blobs_dir.join(prefix).join(hash))
    }

    pub fn next_id(&self, prefix: &str) -> String {
        let existing = self.list_transactions();
        let max_num = existing
            .iter()
            .filter_map(|t| {
                t.id.rsplit('-')
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
            })
            .max()
            .unwrap_or(0);
        format!("{prefix}-{:04}", max_num + 1)
    }

    pub fn capture_paths(
        &self,
        paths: &[PathBuf],
        kind: TxKind,
        label: &str,
        command: &str,
        cwd: &Path,
        max_bytes: u64,
    ) -> Result<Option<Transaction>, String> {
        let mut entries = Vec::new();
        let mut total_bytes = 0u64;
        let mut seen = std::collections::HashSet::new();

        for raw_path in paths {
            let abs = absolutize(raw_path, cwd);
            if !seen.insert(abs.clone()) {
                continue;
            }
            self.capture_single(&abs, &mut entries, &mut total_bytes, max_bytes, false)?;
        }

        if entries.is_empty() {
            return Ok(None);
        }

        let id = self.next_id(match kind {
            TxKind::Auto => "tx",
            TxKind::Snapshot => "snap",
            TxKind::Undo => "undo",
        });

        let tx = Transaction {
            id,
            timestamp: now_unix(),
            kind,
            label: label.to_string(),
            cwd: cwd.to_string_lossy().to_string(),
            command: command.to_string(),
            entries,
            undone: false,
        };
        self.save_tx(&tx)?;
        Ok(Some(tx))
    }

    pub fn capture_directory(
        &self,
        dir: &Path,
        label: &str,
        max_bytes: u64,
    ) -> Result<Transaction, String> {
        let mut entries = Vec::new();
        let mut total_bytes = 0u64;
        self.capture_single(dir, &mut entries, &mut total_bytes, max_bytes, true)?;
        let id = self.next_id("snap");
        let tx = Transaction {
            id,
            timestamp: now_unix(),
            kind: TxKind::Snapshot,
            label: label.to_string(),
            cwd: dir.to_string_lossy().to_string(),
            command: format!("snap save {label}"),
            entries,
            undone: false,
        };
        self.save_tx(&tx)?;
        Ok(tx)
    }

    fn capture_single(
        &self,
        path: &Path,
        entries: &mut Vec<FileEntry>,
        total_bytes: &mut u64,
        max_bytes: u64,
        skip_heavy_dirs: bool,
    ) -> Result<(), String> {
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(_) => {
                entries.push(FileEntry {
                    path: path.to_string_lossy().to_string(),
                    kind: EntryKind::Missing,
                    existed: false,
                    sha256: None,
                    mode: None,
                    size: 0,
                    symlink_target: None,
                    created_path: false,
                });
                return Ok(());
            }
        };

        let ft = meta.file_type();
        if ft.is_symlink() {
            let target = fs::read_link(path)
                .ok()
                .map(|t| t.to_string_lossy().to_string());
            entries.push(FileEntry {
                path: path.to_string_lossy().to_string(),
                kind: EntryKind::Symlink,
                existed: true,
                sha256: None,
                mode: None,
                size: 0,
                symlink_target: target,
                created_path: false,
            });
            return Ok(());
        }

        if ft.is_file() {
            let size = meta.len();
            if *total_bytes + size > max_bytes {
                return Err(format!(
                    "snapshot size limit exceeded ({} MB cap; raise with INTENTSHELL_SNAP_MAX_MB)",
                    max_bytes / (1024 * 1024)
                ));
            }
            let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
            let mut buf = Vec::with_capacity(size.min(1024 * 1024) as usize);
            file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            let hash = self.store_blob(&buf).map_err(|e| e.to_string())?;
            *total_bytes += size;
            entries.push(FileEntry {
                path: path.to_string_lossy().to_string(),
                kind: EntryKind::File,
                existed: true,
                sha256: Some(hash),
                mode: sys::file_mode(&meta),
                size,
                symlink_target: None,
                created_path: false,
            });
            return Ok(());
        }

        if ft.is_dir() {
            entries.push(FileEntry {
                path: path.to_string_lossy().to_string(),
                kind: EntryKind::Dir,
                existed: true,
                sha256: None,
                mode: sys::file_mode(&meta),
                size: 0,
                symlink_target: None,
                created_path: false,
            });
            let dir_iter = match fs::read_dir(path) {
                Ok(it) => it,
                Err(_) => return Ok(()),
            };
            for child in dir_iter.flatten() {
                let name = child.file_name().to_string_lossy().to_string();
                if skip_heavy_dirs
                    && matches!(
                        name.as_str(),
                        ".git" | "target" | "node_modules" | ".intentshell"
                    )
                {
                    continue;
                }
                self.capture_single(
                    &child.path(),
                    entries,
                    total_bytes,
                    max_bytes,
                    skip_heavy_dirs,
                )?;
            }
        }
        Ok(())
    }

    pub fn save_tx(&self, tx: &Transaction) -> Result<(), String> {
        self.ensure_dirs().map_err(|e| e.to_string())?;
        let path = self.tx_dir.join(format!("{}.json", tx.id));
        let json = serde_json::to_string_pretty(tx).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| e.to_string())
    }

    pub fn load_tx(&self, id: &str) -> Result<Transaction, String> {
        let path = self.tx_dir.join(format!("{id}.json"));
        let data =
            fs::read_to_string(&path).map_err(|_| format!("transaction '{id}' not found"))?;
        serde_json::from_str(&data).map_err(|e| e.to_string())
    }

    pub fn list_transactions(&self) -> Vec<Transaction> {
        let mut out = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.tx_dir) {
            for e in entries.flatten() {
                if e.path().extension().and_then(|s| s.to_str()) == Some("json") {
                    if let Ok(data) = fs::read_to_string(e.path()) {
                        if let Ok(tx) = serde_json::from_str::<Transaction>(&data) {
                            out.push(tx);
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.timestamp.cmp(&b.timestamp).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn last_undoable_tx(&self) -> Option<Transaction> {
        self.list_transactions()
            .into_iter()
            .rev()
            .find(|t| t.kind == TxKind::Auto && !t.undone)
    }

    pub fn restore_tx(
        &self,
        id: &str,
        mark_undone: bool,
    ) -> Result<(Transaction, usize, usize), String> {
        let mut tx = self.load_tx(id)?;
        let mut restored = 0usize;
        let mut removed = 0usize;

        // First recreate dirs in forward order so nested files can be written
        for entry in &tx.entries {
            if entry.kind == EntryKind::Dir {
                let p = Path::new(&entry.path);
                if !p.exists() {
                    fs::create_dir_all(p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
                    restored += 1;
                }
                if let Some(mode) = entry.mode {
                    let _ = sys::set_file_mode(p, mode);
                }
            }
        }

        // Restore files & symlinks, or remove paths that did not exist before
        for entry in &tx.entries {
            let p = Path::new(&entry.path);
            match entry.kind {
                EntryKind::File => {
                    if let Some(hash) = &entry.sha256 {
                        if let Some(parent) = p.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        let data = self
                            .load_blob(hash)
                            .map_err(|e| format!("missing blob {hash}: {e}"))?;
                        fs::write(p, data).map_err(|e| format!("restore {}: {e}", p.display()))?;
                        if let Some(mode) = entry.mode {
                            let _ = sys::set_file_mode(p, mode);
                        }
                        restored += 1;
                    }
                }
                EntryKind::Symlink => {
                    if let Some(target) = &entry.symlink_target {
                        let _ = fs::remove_file(p);
                        if let Some(parent) = p.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        sys::symlink(target, p)
                            .map_err(|e| format!("symlink {}: {e}", p.display()))?;
                        restored += 1;
                    }
                }
                EntryKind::Missing => {
                    // Path didn't exist before transaction -> remove if created
                    if let Ok(meta) = fs::symlink_metadata(p) {
                        if meta.is_dir() {
                            let _ = fs::remove_dir_all(p);
                        } else {
                            let _ = fs::remove_file(p);
                        }
                        removed += 1;
                    }
                }
                EntryKind::Dir => {}
            }
        }

        if mark_undone {
            tx.undone = true;
            self.save_tx(&tx)?;
        }

        Ok((tx, restored, removed))
    }

    pub fn delete_tx(&self, id: &str) -> Result<(), String> {
        let path = self.tx_dir.join(format!("{id}.json"));
        fs::remove_file(path).map_err(|_| format!("snapshot '{id}' not found"))
    }

    pub fn total_store_size(&self) -> (usize, u64) {
        let mut count = 0usize;
        let mut bytes = 0u64;
        fn walk(dir: &Path, count: &mut usize, bytes: &mut u64) {
            if let Ok(entries) = fs::read_dir(dir) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, count, bytes);
                    } else if let Ok(m) = e.metadata() {
                        *count += 1;
                        *bytes += m.len();
                    }
                }
            }
        }
        walk(&self.blobs_dir, &mut count, &mut bytes);
        (count, bytes)
    }

    pub fn tx_summary_map(&self) -> HashMap<String, usize> {
        let mut map = HashMap::new();
        for tx in self.list_transactions() {
            *map.entry(format!("{:?}", tx.kind)).or_insert(0) += 1;
        }
        map
    }
}

pub fn absolutize(path: &Path, cwd: &Path) -> PathBuf {
    if path.is_absolute() {
        normalize_path(path)
    } else {
        normalize_path(&cwd.join(path))
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        crate::sys::root_dir()
    } else {
        out
    }
}

/// Identifies paths that a command + redirections will mutate so we can auto-snapshot them.
pub fn extract_mutated_paths(
    args: &[String],
    redirect_targets: &[String],
    cwd: &Path,
) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    for r in redirect_targets {
        if r != "/dev/null" && !r.starts_with('&') {
            targets.push(absolutize(Path::new(r), cwd));
        }
    }
    if args.is_empty() {
        return targets;
    }
    let canon = crate::winvocab::canonicalize(&args[0], &args[1..]);
    let (bin, rest): (&str, Vec<&str>) = match &canon {
        Some(c) => (c.bin, c.args.iter().map(|s| s.as_str()).collect()),
        None => (
            crate::winvocab::base_name(&args[0]),
            args[1..].iter().map(|s| s.as_str()).collect(),
        ),
    };
    let positionals: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|a| !a.starts_with('-') && *a != "--")
        .collect();

    match bin {
        "rm" | "truncate" | "touch" | "mkdir" => {
            for p in positionals {
                if !matches!(p, "/" | "/*" | "." | "..") && !crate::winvocab::is_root_like(p) {
                    targets.push(absolutize(Path::new(p), cwd));
                }
            }
        }
        "mv" => {
            if positionals.len() >= 2 {
                let dst = Path::new(positionals[positionals.len() - 1]);
                let dst_abs = absolutize(dst, cwd);
                let dst_is_dir = dst_abs.is_dir();
                for src in &positionals[..positionals.len() - 1] {
                    let src_abs = absolutize(Path::new(src), cwd);
                    if dst_is_dir {
                        if let Some(name) = src_abs.file_name() {
                            targets.push(dst_abs.join(name));
                        }
                    }
                    targets.push(src_abs);
                }
                if !dst_is_dir {
                    targets.push(dst_abs);
                }
            }
        }
        "cp" => {
            if positionals.len() >= 2 {
                let dst = Path::new(positionals[positionals.len() - 1]);
                let dst_abs = absolutize(dst, cwd);
                if dst_abs.is_dir() {
                    for src in &positionals[..positionals.len() - 1] {
                        if let Some(name) = Path::new(src).file_name() {
                            targets.push(dst_abs.join(name));
                        }
                    }
                } else {
                    targets.push(dst_abs);
                }
            }
        }
        "chmod"
            // Skip mode argument (first positional)
            if positionals.len() >= 2 => {
                for p in &positionals[1..] {
                    targets.push(absolutize(Path::new(p), cwd));
                }
            }
        _ => {}
    }

    targets
}
