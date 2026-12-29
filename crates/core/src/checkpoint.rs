//! Named steps where a test can stop, fail or kill a copy.
//!
//! The engine announces each step it completes. In normal use nobody is listening. In a test, the
//! listener can hold the engine at an exact point, so races are reproduced without sleeping and
//! hoping.

use std::io;
use std::path::Path;

/// What has just been completed for one file, in the order it happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// The temporary file exists next to the destination and belongs to us.
    TemporaryCreated,
    /// Every byte was handed to the system.
    Copied,
    /// The copy was read back and matches the source.
    Verified,
    /// The file has its final name.
    Published,
    /// When moving to another drive, everything arrived and this original is about to be deleted.
    Leaving,
    /// It is gone.
    Left,
}

impl Step {
    /// Those of a copy.
    pub const ALL: [Step; 4] =
        [Step::TemporaryCreated, Step::Copied, Step::Verified, Step::Published];
}

/// Someone who is told about every step. An error stops that file as if the system had failed.
pub trait Checkpoint: Sync {
    fn reached(&self, step: Step, file: &Path) -> io::Result<()>;
}

/// Normal use: nobody is listening.
pub struct Unattended;

impl Checkpoint for Unattended {
    fn reached(&self, _: Step, _: &Path) -> io::Result<()> {
        Ok(())
    }
}
