//! Copies a file or a whole folder.

mod file;
pub(crate) mod moving;
mod patience;
mod progress;
mod report;
mod tree;

pub use crate::win32::is_damaged;
pub use file::{TEMPORARY_PREFIX, copy_file};
pub(crate) use file::{clean, final_name, random};
pub use patience::is_silent;
pub use progress::{Active, Doing, Latest, Progress, Snapshot};
pub use report::{
    Leftover, MAX_PROBLEMS, Outcome, Problem, Rejection, Report, Side, Stage, Stay, Summary,
    Trouble,
};
pub use tree::{QUEUE, copy};

use crate::checkpoint::Checkpoint;
use crate::checkpoint::Unattended;
use crate::control::Control;
use crate::journal::Journal;
use std::ffi::OsString;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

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
    /// Only these, out of everything that is directly inside the source, which is a folder. The
    /// destination is then the folder that receives them.
    pub only: Option<&'a [OsString]>,
    /// Out of what is missing, only these files and folders, from the root of the copy. The rest is
    /// left for another time.
    pub among: Option<&'a [PathBuf]>,
    /// How many files at once, when copying a folder.
    pub jobs: usize,
    pub control: &'a Control,
    pub progress: &'a Progress,
    /// Where to write down what is done, and where to find what earlier runs did.
    pub journal: Option<&'a Journal>,
    /// Who decides about what already exists inside a folder. Without anybody, and for a file on its
    /// own, it stays as it was and is reported.
    pub judge: Option<&'a dyn Judge>,
    pub checkpoint: &'a dyn Checkpoint,
}

/// Something with the same name is already at the destination.
pub struct Clash<'a> {
    /// As the person knows it.
    pub path: &'a Path,
    pub arriving: &'a Metadata,
    pub there: &'a Metadata,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// What is there stays, and nothing arrives.
    Skip,
    /// What is there goes away, but only once the new one is complete and checked.
    Replace,
    /// The new one gets another name.
    KeepBoth,
}

/// Decides about one clash at a time, in a thread of its own: everything else goes on meanwhile.
pub trait Judge: Sync {
    /// `None` leaves it for later, and ends the questions.
    fn decide(&self, clash: &Clash) -> Option<Decision>;
}

impl<'a> Request<'a> {
    /// The careful way: everything is verified, one file at a time, and nothing is replaced.
    pub fn new(
        source: &'a Path,
        destination: &'a Path,
        control: &'a Control,
        progress: &'a Progress,
    ) -> Self {
        Self {
            source,
            destination,
            verify: Verify::Blake3,
            only: None,
            among: None,
            jobs: 1,
            control,
            progress,
            journal: None,
            judge: None,
            checkpoint: &Unattended,
        }
    }

    /// Whether to stop. During a pause it takes as long to answer as the pause lasts.
    fn cancelled(&self) -> bool {
        !self.control.may_go_on()
    }

    /// The journal, only if this copy had begun some other time.
    fn resumed(&self) -> Option<&Journal> {
        self.journal.filter(|journal| journal.is_resumed())
    }

    /// Whether an earlier run had begun to take the originals away. What is not there already went.
    fn was_leaving(&self) -> bool {
        self.journal.is_some_and(Journal::is_leaving)
    }
}
