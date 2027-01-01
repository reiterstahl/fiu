//! Copies a file or a whole folder.

pub mod audit;
mod check;
mod file;
mod ledger;
pub(crate) mod moving;
mod patience;
mod progress;
mod report;
mod tree;
mod unwanted;

pub use crate::win32::is_damaged;
pub use audit::Sums;
pub(crate) use audit::{Unlisted, list_copy};
pub use file::{TEMPORARY_PREFIX, copy_file};
pub(crate) use file::{clean, final_name, random};
pub use ledger::Tally;
pub use patience::is_silent;
pub use progress::{Active, Away, Doing, Latest, Progress, Snapshot};
pub use report::{
    Leftover, MAX_PROBLEMS, Outcome, Problem, Rejection, Report, Side, Stage, Stay, Summary,
    Trouble,
};
pub use tree::{QUEUE, copy};
pub(crate) use unwanted::Said;
pub use unwanted::Unwanted;

use crate::checkpoint::Checkpoint;
use crate::checkpoint::Unattended;
use crate::control::Control;
use crate::journal::Journal;
use std::ffi::{OsStr, OsString};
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
    /// What the person takes out while it is copied. It is looked at all the time.
    pub unwanted: Option<&'a Unwanted>,
    /// The file that this is about, from the root of the copy. Only the engine fills it, for each of
    /// the ones that it copies.
    pub current: Option<&'a Path>,
    /// How much of that file came from the cloud, if it was only there. Also filled by the engine.
    pub away: Option<&'a Away<'a>>,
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
    /// Where to leave the SHA-256 of every file that arrives, if somebody wants a list.
    pub sums: Option<&'a Sums>,
}

/// Something with the same name is already at the destination.
pub struct Clash<'a> {
    /// As the person knows it.
    pub path: &'a Path,
    /// Where the other one comes from, also as the person knows it.
    pub source: &'a Path,
    pub arriving: &'a Metadata,
    pub there: &'a Metadata,
    /// How the new one would be called if both stay. `None` if it could not be found out.
    pub free_name: &'a dyn Fn(Naming) -> Option<OsString>,
}

/// How the new one is called when both stay. The one that was there keeps its name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Naming {
    /// `photo (2).jpg`, as Windows does.
    #[default]
    Parentheses,
    /// `photo-001.jpg`
    Hyphen,
    /// `photo_001.jpg`
    Underscore,
}

impl Naming {
    pub const ALL: [Self; 3] = [Self::Parentheses, Self::Hyphen, Self::Underscore];

    /// The names to try, one after the other.
    pub fn names(self, name: &OsStr) -> impl Iterator<Item = OsString> {
        let path = Path::new(name);
        let stem = path.file_stem().unwrap_or(name).to_owned();
        let extension = path.extension().map(OsStr::to_owned);
        (1_u64..).map(move |number| {
            let mut new = stem.clone();
            new.push(match self {
                Self::Parentheses => format!(" ({})", number + 1),
                Self::Hyphen => format!("-{number:03}"),
                Self::Underscore => format!("_{number:03}"),
            });
            if let Some(extension) = &extension {
                new.push(".");
                new.push(extension);
            }
            new
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// What is there stays, and nothing arrives.
    Skip,
    /// What is there goes away, but only once the new one is complete and checked.
    Replace,
    /// The new one gets another name.
    KeepBoth(Naming),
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
            unwanted: None,
            current: None,
            away: None,
            jobs: 1,
            control,
            progress,
            journal: None,
            judge: None,
            checkpoint: &Unattended,
            sums: None,
        }
    }

    /// Whether to stop. During a pause it takes as long to answer as the pause lasts.
    fn cancelled(&self) -> bool {
        !self.control.may_go_on() || self.is_dropped()
    }

    /// The same, without waiting for anything.
    fn is_stopped(&self) -> bool {
        self.control.is_cancelled() || self.is_dropped()
    }

    /// Whether the person took that out of the copy.
    fn is_out(&self, relative: &Path) -> bool {
        self.unwanted.is_some_and(|unwanted| unwanted.is_out(relative))
    }

    /// Whether they did so with the file that this is about.
    fn is_dropped(&self) -> bool {
        self.current.is_some_and(|current| self.is_out(current))
    }

    /// The same request, only about that file.
    fn about<'b>(&'b self, relative: &'b Path, away: Option<&'b Away<'b>>) -> Request<'b> {
        Request { current: Some(relative), away, ..*self }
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
