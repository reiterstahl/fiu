//! Copies a file or a whole folder.

mod file;
mod progress;
mod report;
mod tree;

pub use file::{TEMPORARY_PREFIX, copy_file};
pub(crate) use file::{final_name, random};
pub use progress::{Progress, Snapshot};
pub use report::{
    Leftover, MAX_PROBLEMS, Outcome, Problem, Rejection, Report, Side, Stage, Summary, Trouble,
};
pub use tree::{QUEUE, copy};

use crate::checkpoint::Checkpoint;
use crate::journal::Journal;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verify {
    /// Sends the copy to the drive, reads it back from there and compares its BLAKE3 hash with that
    /// of the source.
    Blake3,
    /// Only compares their sizes, and leaves the copy to Windows, which writes it when it can.
    None,
}

pub struct Request<'a> {
    pub source: &'a Path,
    /// The exact final path, not the folder to put it in. Missing folders are created.
    pub destination: &'a Path,
    pub verify: Verify,
    /// How many files at once, when copying a folder.
    pub jobs: usize,
    /// Set it to true, from any thread, to stop.
    pub cancel: &'a AtomicBool,
    pub progress: &'a Progress,
    /// Where to write down what is done, and where to find what earlier runs did.
    pub journal: Option<&'a Journal>,
    pub checkpoint: &'a dyn Checkpoint,
}

impl Request<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The journal, only if this copy had begun some other time.
    fn resumed(&self) -> Option<&Journal> {
        self.journal.filter(|journal| journal.is_resumed())
    }
}
