use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::sys;
use serde::{Deserialize, Serialize};

use crate::history::now_unix;
use crate::sha256::sha256_hex;

/// How the error for a command that is too big to snapshot begins.
pub const OVER_LIMIT: &str = "snapshot size limit exceeded";

/// What `snap prune` removed, or would remove.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pruned {
    pub transactions: usize,
    pub blobs: usize,
    pub bytes: u64,
}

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
    /// How many paths `undo` left alone because the command did not make them.
    #[serde(skip)]
    pub kept: usize,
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
        } else if let Ok(file) = fs::File::options().append(true).open(&blob_path) {
            // In use again: `prune` leaves recent blobs alone.
            let _ = file.set_modified(std::time::SystemTime::now());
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

        let prefix = match kind {
            TxKind::Auto => "tx",
            TxKind::Snapshot => "snap",
            TxKind::Undo => "undo",
        };
        let mut tx = Transaction {
            id: String::new(),
            timestamp: now_unix(),
            kind,
            label: label.to_string(),
            cwd: cwd.to_string_lossy().to_string(),
            command: command.to_string(),
            entries,
            undone: false,
            kept: 0,
        };
        self.save_new(&mut tx, prefix)?;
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
        let mut tx = Transaction {
            id: String::new(),
            timestamp: now_unix(),
            kind: TxKind::Snapshot,
            label: label.to_string(),
            cwd: dir.to_string_lossy().to_string(),
            command: format!("snap save {label}"),
            entries,
            undone: false,
            kept: 0,
        };
        self.save_new(&mut tx, "snap")?;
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
                    "{OVER_LIMIT} ({} MB cap; raise with INTENTSHELL_SNAP_MAX_MB)",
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

    /// Save a new record under a number no other has. Another shell, or a
    /// background job, may be saving one at the same moment.
    fn save_new(&self, tx: &mut Transaction, prefix: &str) -> Result<(), String> {
        self.ensure_dirs().map_err(|e| e.to_string())?;
        let next = self.next_id(prefix);
        let mut number: usize = next
            .rsplit('-')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(1);
        loop {
            tx.id = format!("{prefix}-{number:04}");
            let path = self.tx_dir.join(format!("{}.json", tx.id));
            match fs::File::options().write(true).create_new(true).open(path) {
                Ok(mut file) => {
                    let json = serde_json::to_string_pretty(tx).map_err(|e| e.to_string())?;
                    return std::io::Write::write_all(&mut file, json.as_bytes())
                        .map_err(|e| e.to_string());
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
                Err(e) => return Err(e.to_string()),
            }
        }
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

    fn made_path(&self, id: &str) -> PathBuf {
        self.tx_dir.join(format!("{id}.made"))
    }

    /// Write down what is inside the directories that the command of record
    /// `id` made, so that `undo` can tell it from what is added later.
    pub fn note_made(&self, id: &str, made: &[PathBuf]) {
        fn walk(dir: &Path, list: &mut Vec<u8>) {
            for child in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = child.path();
                list.extend_from_slice(path.to_string_lossy().as_bytes());
                list.push(0);
                if child.file_type().is_ok_and(|t| t.is_dir()) {
                    walk(&path, list);
                }
            }
        }
        let is_dir = |p: &&PathBuf| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        let dirs: Vec<&PathBuf> = made.iter().filter(is_dir).collect();
        if dirs.is_empty() {
            return;
        }
        let mut list = Vec::new();
        for dir in dirs {
            walk(dir, &mut list);
        }
        // Without the list `undo` removes the whole directory.
        if let Err(e) = fs::write(self.made_path(id), list) {
            errln!("intentshell: undo record {id}: {e}");
        }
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
        let made: Option<std::collections::HashSet<String>> =
            fs::read(self.made_path(id)).ok().map(|list| {
                list.split(|b| *b == 0)
                    .map(|p| String::from_utf8_lossy(p).into_owned())
                    .collect()
            });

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
                        // Writing would go through a link to another file.
                        if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
                            fs::remove_file(p)
                                .map_err(|e| format!("restore {}: {e}", p.display()))?;
                        }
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
                        match &made {
                            Some(made) if meta.is_dir() => {
                                let kept = remove_made(p, made);
                                tx.kept += kept;
                                if kept > 0 {
                                    continue;
                                }
                            }
                            _ if meta.is_dir() => {
                                let _ = fs::remove_dir_all(p);
                            }
                            _ => {
                                let _ = fs::remove_file(p);
                            }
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
        let _ = fs::remove_file(self.made_path(id));
        fs::remove_file(path).map_err(|_| format!("snapshot '{id}' not found"))
    }

    /// Delete records made before `before` (seconds since 1970), then the
    /// stored contents that no record uses. Manual snapshots stay unless
    /// `manual`. Contents written within `grace` stay too, because another
    /// shell may not have saved its record yet.
    pub fn prune(
        &self,
        before: u64,
        manual: bool,
        grace: std::time::Duration,
        dry_run: bool,
    ) -> Result<Pruned, String> {
        let mut pruned = Pruned::default();
        let mut used = std::collections::HashSet::new();
        let mut old = Vec::new();
        let records = match fs::read_dir(&self.tx_dir) {
            Ok(records) => records,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(pruned),
            Err(e) => return Err(format!("{}: {e}", self.tx_dir.display())),
        };
        for record in records {
            let path = record.map_err(|e| e.to_string())?.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            // A record that cannot be read may still need its contents.
            let tx: Transaction = fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|data| serde_json::from_str(&data).map_err(|e| e.to_string()))
                .map_err(|e| format!("{}: {e}; nothing was removed", path.display()))?;
            if tx.timestamp < before && (manual || tx.kind != TxKind::Snapshot) {
                old.push(path);
            } else {
                used.extend(tx.entries.into_iter().filter_map(|e| e.sha256));
            }
        }
        pruned.transactions = old.len();
        if !dry_run {
            for path in old {
                let _ = fs::remove_file(path.with_extension("made"));
                fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        let now = std::time::SystemTime::now();
        for dir in fs::read_dir(&self.blobs_dir)
            .into_iter()
            .flatten()
            .flatten()
        {
            for blob in fs::read_dir(dir.path()).into_iter().flatten().flatten() {
                if used.contains(blob.file_name().to_string_lossy().as_ref()) {
                    continue;
                }
                let Ok(meta) = blob.metadata() else {
                    continue;
                };
                let age = meta
                    .modified()
                    .ok()
                    .and_then(|m| now.duration_since(m).ok())
                    .unwrap_or_default();
                if age < grace {
                    continue;
                }
                if !dry_run && fs::remove_file(blob.path()).is_err() {
                    continue;
                }
                pruned.blobs += 1;
                pruned.bytes += meta.len();
            }
        }
        Ok(pruned)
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

/// Remove from `dir` what is listed in `made`, and `dir` if that empties it.
/// Returns how many files and directories stay because they are not listed.
fn remove_made(dir: &Path, made: &std::collections::HashSet<String>) -> usize {
    let mut kept = 0;
    for child in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = child.path();
        if !made.contains(path.to_string_lossy().as_ref()) {
            kept += 1;
        } else if child.file_type().is_ok_and(|t| t.is_dir()) {
            kept += remove_made(&path, made);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
    if kept == 0 {
        let _ = fs::remove_dir(dir);
    }
    kept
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
            push_written(&mut targets, absolutize(Path::new(r), cwd));
        }
    }
    if args.is_empty() {
        return targets;
    }
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = &args[crate::risk::behind_wrappers(&words).unwrap_or(0)..];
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
                    let mut path = absolutize(Path::new(p), cwd);
                    // `mkdir -p a/b` also makes `a`.
                    if bin == "mkdir" {
                        let missing = |p: &&Path| fs::symlink_metadata(p).is_err();
                        if let Some(top) = path.ancestors().skip(1).take_while(missing).last() {
                            path = top.into();
                        }
                    }
                    targets.push(path);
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
        "tee" => {
            for p in positionals {
                push_written(&mut targets, absolutize(Path::new(p), cwd));
            }
        }
        "ln" => targets.extend(ln_paths(&rest, cwd)),
        "sed" => targets.extend(sed_paths(&rest, cwd)),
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

/// A file that a command writes into. Writing through a symbolic link changes
/// the file it points at, so that is recorded too. Devices are not files.
fn push_written(targets: &mut Vec<PathBuf>, path: PathBuf) {
    if path.starts_with("/dev") {
        return;
    }
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        if let Ok(real) = fs::canonicalize(&path) {
            targets.push(real);
        }
    }
    targets.push(path);
}

/// The names that `ln` creates or replaces.
fn ln_paths(args: &[&str], cwd: &Path) -> Vec<PathBuf> {
    let mut names = Vec::new();
    let mut into = None;
    let mut args = args.iter();
    while let Some(a) = args.next() {
        match *a {
            "-t" => into = args.next().copied(),
            a if a.starts_with("--target-directory=") => {
                into = a.split_once('=').map(|(_, d)| d);
            }
            a if a.starts_with('-') && a.len() > 1 => {}
            a => names.push(a),
        }
    }
    let inside = |dir: &Path, sources: &[&str]| -> Vec<PathBuf> {
        sources
            .iter()
            .filter_map(|s| Path::new(s).file_name().map(|n| dir.join(n)))
            .collect()
    };
    if let Some(dir) = into {
        return inside(&absolutize(Path::new(dir), cwd), &names);
    }
    match names.as_slice() {
        [] => Vec::new(),
        [only] => inside(cwd, &[only]),
        [sources @ .., last] => {
            let last = absolutize(Path::new(last), cwd);
            if last.is_dir() {
                inside(&last, sources)
            } else {
                vec![last]
            }
        }
    }
}

/// The files that `sed -i` rewrites, with the backups it makes.
fn sed_paths(args: &[&str], cwd: &Path) -> Vec<PathBuf> {
    let mut suffix = None;
    let mut script_given = false;
    let mut words = Vec::new();
    let mut args = args.iter();
    while let Some(a) = args.next() {
        if *a == "-e" || *a == "-f" {
            script_given = true;
            args.next();
        } else if a.starts_with("--expression") || a.starts_with("--file") {
            script_given = true;
        } else if let Some(s) = a.strip_prefix("--in-place") {
            suffix = Some(s.trim_start_matches('='));
        } else if a.starts_with('-') && !a.starts_with("--") && a.len() > 1 {
            // `-i`, `-i.bak` and bundles such as `-ni`.
            if let Some(at) = a.find('i') {
                suffix = Some(&a[at + 1..]);
            }
        } else if !a.is_empty() && !a.starts_with("--") {
            // BSD sed takes the suffix as a word of its own: `-i ''`.
            words.push(*a);
        }
    }
    let Some(suffix) = suffix else {
        return Vec::new();
    };
    let files = words.iter().skip(usize::from(!script_given));
    let mut targets = Vec::new();
    for file in files {
        push_written(&mut targets, absolutize(Path::new(file), cwd));
        if !suffix.is_empty() {
            targets.push(absolutize(Path::new(&format!("{file}{suffix}")), cwd));
        }
    }
    targets
}
