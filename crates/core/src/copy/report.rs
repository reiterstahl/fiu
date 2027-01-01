//! What happened, in full for one file and in short for many.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

/// Problems kept with all their details. The rest are only counted, so that a disk with a million
/// unreadable files does not fill the memory.
pub const MAX_PROBLEMS: usize = 1000;

#[derive(Debug)]
pub struct Report {
    pub outcome: Outcome,
    /// Our temporary, if it could not be deleted.
    pub leftover: Option<Leftover>,
}

#[derive(Debug)]
pub struct Leftover {
    pub path: PathBuf,
    pub error: io::Error,
}

#[derive(Debug)]
pub enum Outcome {
    /// The destination has the whole file. `compared` says whether its content was read back.
    Published {
        bytes: u64,
        compared: bool,
        /// It had other streams, and the drive where it arrived cannot keep them.
        stripped: bool,
    },
    /// An earlier run of this same copy had left it done, and it is still fine.
    Confirmed {
        bytes: u64,
        stripped: bool,
    },
    /// Something already had that name. It was not touched.
    Conflict {
        path: PathBuf,
    },
    Cancelled,
    /// The request makes no sense, and nothing was created.
    Rejected {
        path: PathBuf,
        reason: Rejection,
    },
    Failed {
        stage: Stage,
        path: PathBuf,
        error: io::Error,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    SourceMissing,
    SourceIsLink,
    DestinationIsFolder,
    DestinationIsFile,
    DestinationIsLink,
    Overlap,
    SameFile,
    BadName,
    TooBigForDrive,
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::SourceMissing => "the source does not exist",
            Self::SourceIsLink => {
                "it is a link or another kind of redirection, and they are not followed"
            }
            Self::DestinationIsFolder => "there is a folder with the name of this file",
            Self::DestinationIsFile => "there is a file with the name of this folder",
            Self::DestinationIsLink => "the destination is a link, and they are not followed",
            Self::Overlap => "one of the folders is inside the other",
            Self::SameFile => "source and destination are the same file",
            Self::BadName => "this is not a valid file name",
            Self::TooBigForDrive => {
                "the drive uses FAT32, which does not hold files of 4 GiB or more, even if it is empty"
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Source,
    Destination,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Listing,
    OpeningSource,
    CheckingDestination,
    /// The source is only in the cloud.
    Downloading,
    Copying,
    Flushing,
    Comparing,
    Publishing,
    FinishingFolder,
    /// Changing the name of something, inside its drive.
    Moving,
    /// Deleting an original whose copy is safe.
    Removing,
    /// Writing the list of sums of what arrived.
    WritingList,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Listing => "listing the folder",
            Self::OpeningSource => "opening the source",
            Self::CheckingDestination => "checking the destination",
            Self::Downloading => "downloading it from the cloud",
            Self::Copying => "copying",
            Self::Flushing => "sending it to the drive",
            Self::Comparing => "comparing the copy with the source",
            Self::Publishing => "giving the copy its final name",
            Self::FinishingFolder => "setting the folder's dates",
            Self::Moving => "moving it",
            Self::Removing => "deleting the original",
            Self::WritingList => "writing the list of sums",
        })
    }
}

/// Why an original was not deleted, although its copy arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stay {
    /// It, or its copy, is not as it was.
    Changed,
    /// It has other streams, and the other drive cannot keep them.
    HasMore,
}

impl fmt::Display for Stay {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Changed => "the original or its copy changed in the meantime",
            Self::HasMore => "it has additional data that the other drive cannot keep",
        })
    }
}

/// The result of a whole copy.
#[derive(Debug, Default)]
pub struct Summary {
    /// The request makes no sense, and nothing was created.
    pub rejected: Option<(PathBuf, Rejection)>,
    /// It stopped before the end because somebody asked.
    pub cancelled: bool,
    /// The drive on that side went away, and the copy stopped. What failed because of that is not
    /// counted as an error.
    pub lost: Option<Side>,
    /// The drive on that side is there, but it does not answer to anything, and the copy stopped.
    pub silent: Option<Side>,
    pub published: u64,
    /// Files that an earlier run of this same copy had left done.
    pub confirmed: u64,
    /// How many of those were read back and compared.
    pub compared: u64,
    pub bytes: u64,
    /// Files that the person chose to leave as they were.
    pub skipped: u64,
    pub conflicts: u64,
    pub errors: u64,
    /// Files that are missing and that nobody asked for this time.
    pub untried: u64,
    /// How many of the errors are links, which are left where they are.
    pub links: u64,
    /// Files that arrived without their other streams, because the drive cannot keep them.
    pub stripped: u64,
    /// Originals deleted after a move to another drive.
    pub removed: u64,
    /// It was a move inside one drive: nothing was copied.
    pub renamed: bool,
    /// At least one of the errors may not happen the next time, such as a file that was in use.
    pub worth_retrying: bool,
    /// The first [`MAX_PROBLEMS`], in the order they happened.
    pub problems: Vec<Arc<Problem>>,
    /// Where the list of sums of everything that arrived is, if somebody asked for it.
    pub list: Option<PathBuf>,
    /// Files that arrived and are not in it, because their names cannot be written.
    pub unlisted: u64,
    /// Windows' own folders at the root of a drive, such as the recycle bin.
    pub left_out: Vec<PathBuf>,
}

impl Summary {
    pub fn is_complete(&self) -> bool {
        self.rejected.is_none()
            && !self.is_halfway()
            && self.conflicts == 0
            && self.errors == 0
            && self.untried == 0
    }

    /// Whether every file arrived, except the links and those that somebody chose to leave.
    pub(crate) fn is_all_there(&self) -> bool {
        self.rejected.is_none()
            && !self.is_halfway()
            && self.conflicts == 0
            && self.errors == self.links
            && self.untried == 0
    }

    /// It stopped before the end.
    pub fn is_halfway(&self) -> bool {
        self.cancelled || self.lost.is_some() || self.silent.is_some()
    }
}

#[derive(Debug)]
pub struct Problem {
    /// As the person knows it.
    pub path: PathBuf,
    /// The same from the root of the copy, to be able to ask for it again. `None` if it is not about
    /// one file or folder in particular.
    pub relative: Option<PathBuf>,
    pub trouble: Trouble,
}

#[derive(Debug)]
pub enum Trouble {
    /// Something already had that name. It was not touched.
    Exists,
    /// It cannot be copied as it is.
    Unsuitable(Rejection),
    Failed {
        stage: Stage,
        error: io::Error,
    },
    /// It arrived, but the original is still there too.
    Stays(Stay),
    /// A temporary of ours that could not be deleted.
    Leftover(io::Error),
}
