//! How the copy is going. Whoever wants to show it looks whenever it likes: the engine never waits
//! for a screen, and nothing piles up if nobody looks.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

#[derive(Default)]
pub struct Progress {
    found_files: AtomicU64,
    found_bytes: AtomicU64,
    all_found: AtomicBool,
    copied_bytes: AtomicU64,
    compared_bytes: AtomicU64,
    published_files: AtomicU64,
    published_bytes: AtomicU64,
    confirmed_files: AtomicU64,
    confirmed_bytes: AtomicU64,
    left_bytes: AtomicU64,
    conflicts: AtomicU64,
    errors: AtomicU64,
    current: Mutex<PathBuf>,
}

/// The numbers at one moment. They are read one by one, so they may be slightly apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub found_files: u64,
    pub found_bytes: u64,
    /// Until this is true, the totals are still growing.
    pub all_found: bool,
    /// Bytes handed to the system, including files that are still halfway.
    pub copied_bytes: u64,
    /// Bytes read back from the drive and compared.
    pub compared_bytes: u64,
    pub published_files: u64,
    pub published_bytes: u64,
    /// Done by an earlier run of the same copy.
    pub confirmed_files: u64,
    pub confirmed_bytes: u64,
    /// Of files that were looked at and will not arrive.
    pub left_bytes: u64,
    pub conflicts: u64,
    pub errors: u64,
    /// The last file that was started, by its real path. Only its name is fit to be shown.
    pub current: PathBuf,
}

impl Progress {
    pub fn look(&self) -> Snapshot {
        Snapshot {
            found_files: self.found_files.load(Relaxed),
            found_bytes: self.found_bytes.load(Relaxed),
            all_found: self.all_found.load(Relaxed),
            copied_bytes: self.copied_bytes.load(Relaxed),
            compared_bytes: self.compared_bytes.load(Relaxed),
            published_files: self.published_files.load(Relaxed),
            published_bytes: self.published_bytes.load(Relaxed),
            confirmed_files: self.confirmed_files.load(Relaxed),
            confirmed_bytes: self.confirmed_bytes.load(Relaxed),
            left_bytes: self.left_bytes.load(Relaxed),
            conflicts: self.conflicts.load(Relaxed),
            errors: self.errors.load(Relaxed),
            current: self.current.lock().map(|path| path.clone()).unwrap_or_default(),
        }
    }

    pub(super) fn found(&self, bytes: u64) {
        self.found_files.fetch_add(1, Relaxed);
        self.found_bytes.fetch_add(bytes, Relaxed);
    }

    pub(super) fn all_found(&self) {
        self.all_found.store(true, Relaxed);
    }

    pub(super) fn started(&self, file: &Path) {
        if let Ok(mut current) = self.current.lock() {
            file.clone_into(&mut current);
        }
    }

    pub(super) fn published(&self, bytes: u64) {
        self.published_files.fetch_add(1, Relaxed);
        self.published_bytes.fetch_add(bytes, Relaxed);
    }

    pub(super) fn confirmed(&self, bytes: u64) {
        self.confirmed_files.fetch_add(1, Relaxed);
        self.confirmed_bytes.fetch_add(bytes, Relaxed);
    }

    pub(super) fn left(&self, bytes: u64) {
        self.left_bytes.fetch_add(bytes, Relaxed);
    }

    pub(super) fn conflict(&self) {
        self.conflicts.fetch_add(1, Relaxed);
    }

    pub(super) fn error(&self) {
        self.errors.fetch_add(1, Relaxed);
    }

    /// Follows one file, and forgets its bytes if it does not get to the end.
    pub(super) fn follow(&self, size: u64) -> Follow<'_> {
        Follow { progress: self, size, copied: 0, compared: 0, finished: false }
    }
}

pub(super) struct Follow<'a> {
    progress: &'a Progress,
    size: u64,
    copied: u64,
    compared: u64,
    finished: bool,
}

impl Follow<'_> {
    /// `total` counts from the start of the file. Its extra streams are not part of its size.
    pub fn copied(&mut self, total: u64) {
        let total = total.min(self.size).max(self.copied);
        self.progress.copied_bytes.fetch_add(total - self.copied, Relaxed);
        self.copied = total;
    }

    pub fn compared(&mut self, more: u64) {
        self.progress.compared_bytes.fetch_add(more, Relaxed);
        self.compared += more;
    }

    pub fn finish(&mut self) {
        self.finished = true;
    }
}

impl Drop for Follow<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.progress.copied_bytes.fetch_sub(self.copied, Relaxed);
            self.progress.compared_bytes.fetch_sub(self.compared, Relaxed);
        }
    }
}
