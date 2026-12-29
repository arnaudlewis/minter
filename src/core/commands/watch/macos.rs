// FSEvents can deliver saves several seconds late. Check metadata for known
// inputs and only walk the tree again when directory entries change.
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::is_input;

#[derive(PartialEq)]
struct Stamp {
    inode: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let m = fs::metadata(path)?;
    Ok(Stamp {
        inode: m.ino(),
        changed: (m.ctime(), m.ctime_nsec()),
        modified: (m.mtime(), m.mtime_nsec()),
    })
}

#[derive(Default)]
pub(super) struct Snapshot {
    dirs: HashMap<PathBuf, Option<Stamp>>,
    files: HashMap<PathBuf, Option<Stamp>>,
}

impl Snapshot {
    pub(super) fn scan(root: &Path) -> Self {
        let mut snapshot = Self::default();
        for entry in walkdir::WalkDir::new(root) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    eprintln!("watch error: {e}");
                    continue;
                }
            };
            // WalkDir follows the root even when it reports it as a symlink.
            let entries = if entry.depth() == 0 || entry.file_type().is_dir() {
                &mut snapshot.dirs
            } else if is_input(entry.path()) {
                &mut snapshot.files
            } else {
                continue;
            };
            let path = entry.into_path();
            let value =
                stamp(&path).inspect_err(|e| eprintln!("watch error: {}: {e}", path.display()));
            entries.insert(path, value.ok());
        }
        // Keep watching for the root to reappear after removal.
        if snapshot.dirs.is_empty() {
            snapshot.dirs.insert(root.to_owned(), None);
        }
        snapshot
    }

    pub(super) fn changes(&mut self, root: &Path) -> Vec<PathBuf> {
        let mut changes = Vec::new();
        if self.dirs.iter().any(|(p, old)| stamp(p).ok() != *old) {
            let mut next = Self::scan(root);
            for (path, value) in &next.files {
                if self.files.get(path) != Some(value) {
                    changes.push(path.clone());
                }
            }
            for path in self.files.keys() {
                if !next.files.contains_key(path) {
                    if matches!(path.try_exists(), Ok(false)) {
                        changes.push(path.clone());
                    } else {
                        // A failed directory read is not a deletion.
                        next.files.insert(path.clone(), None);
                    }
                }
            }
            *self = next;
        } else {
            for (path, old) in &mut self.files {
                let current = stamp(path);
                if let Err(e) = &current
                    && old.is_some()
                {
                    eprintln!("watch error: {}: {e}", path.display());
                }
                let value = current.ok();
                if *old != value {
                    *old = value;
                    changes.push(path.clone());
                }
            }
        }
        changes
    }
}
