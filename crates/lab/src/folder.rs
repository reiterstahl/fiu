//! A folder for one test, and shortcuts to run the engine in it.

use fiu_core::checkpoint::Checkpoint;
use fiu_core::copy::{Progress, Report, Request, Summary, TEMPORARY_PREFIX, Verify, copy_file};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::{env, fs, process};

pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("fiu-test-{}-{number}", process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Default for Folder {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("could not clean up {}: {e}", self.0.display());
        }
    }
}

pub fn copy(from: &Path, to: &Path, verify: Verify, checkpoint: &dyn Checkpoint) -> Report {
    copy_until(from, to, verify, checkpoint, &AtomicBool::new(false))
}

pub fn copy_until(
    source: &Path,
    destination: &Path,
    verify: Verify,
    checkpoint: &dyn Checkpoint,
    cancel: &AtomicBool,
) -> Report {
    let progress = &Progress::default();
    copy_file(&Request { source, destination, verify, jobs: 1, cancel, progress, checkpoint })
}

/// Copies a folder, comparing every file.
pub fn copy_tree(
    source: &Path,
    destination: &Path,
    jobs: usize,
    checkpoint: &dyn Checkpoint,
) -> Summary {
    fiu_core::copy::copy(&Request {
        source,
        destination,
        verify: Verify::Blake3,
        jobs,
        cancel: &AtomicBool::new(false),
        progress: &Progress::default(),
        checkpoint,
    })
}

/// Everything inside a folder, with its content. Folders have none.
pub fn contents(folder: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![folder.to_owned()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            let content = if path.is_dir() {
                pending.push(path.clone());
                None
            } else {
                Some(fs::read(&path).unwrap())
            };
            found.insert(path.strip_prefix(folder).unwrap().to_owned(), content);
        }
    }
    found
}

/// The engine's temporary files in a folder.
pub fn temporaries(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name().unwrap().to_str().is_some_and(|n| n.starts_with(TEMPORARY_PREFIX))
        })
        .collect()
}

/// Bytes that look random and are always the same.
pub fn sample(bytes: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut data = Vec::with_capacity(bytes + 8);
    while data.len() < bytes {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        data.extend_from_slice(&state.to_le_bytes());
    }
    data.truncate(bytes);
    data
}
