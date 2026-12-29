//! A copy from beginning to end, even if it takes several runs, several days or several letters.

use crate::awake::Awake;
use crate::checkpoint::Checkpoint;
use crate::control::Control;
use crate::copy::{Judge, Progress, Request, Side, Summary, Verify, copy, final_name, random};
use crate::journal::{self, Journal, Order};
use crate::volume::Place;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::{env, fs};

/// Where the journals of unfinished copies are kept.
#[derive(Clone, Debug)]
pub struct Store(PathBuf);

/// A new copy, as somebody asks for it. The fields are those of [`Request`].
#[derive(Clone, Debug)]
pub struct Wanted<'a> {
    pub source: &'a Path,
    pub destination: &'a Path,
    pub only: Option<Vec<OsString>>,
    pub verify: Verify,
    pub jobs: usize,
}

/// A copy that did not get to the end.
#[derive(Clone, Debug)]
pub struct Unfinished {
    pub id: u64,
    pub order: Order,
}

impl Store {
    /// Inside this person's local data, which stays in this computer.
    pub fn of_this_person() -> Option<Self> {
        let local = env::var_os("LOCALAPPDATA").filter(|path| !path.is_empty())?;
        Some(Self(Path::new(&local).join("Fiu").join("unfinished")))
    }

    pub fn at(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// The copies that can be picked up, from oldest to newest. It leaves alone whatever it does not
    /// understand.
    pub fn unfinished(&self) -> io::Result<Vec<Unfinished>> {
        let mut found: Vec<_> = journal::list(&self.0)?
            .into_iter()
            .filter_map(|id| Some(Unfinished { id, order: journal::peek(&self.0, id).ok()? }))
            .collect();
        found.sort_by_key(|unfinished| (unfinished.order.started, unfinished.id));
        Ok(found)
    }

    /// Goes on with the copy between those two places if it was left halfway, or begins a new one.
    pub fn begin(&self, wanted: &Wanted) -> io::Result<Operation> {
        let Wanted { source, destination, ref only, verify, jobs } = *wanted;
        // For a file, `folder\` is not a name, and a place would not remember that ending.
        if !fs::symlink_metadata(source).is_ok_and(|found| found.is_dir())
            && final_name(destination).is_err()
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let (source, destination) = (Place::of(source)?, Place::of(destination)?);
        let same = |old: &Unfinished| {
            old.order.source.is(&source)
                && old.order.destination.is(&destination)
                && old.order.only == *only
        };
        if let Some(old) = self.unfinished()?.into_iter().find(same) {
            let mut operation = self.resume(old.id)?;
            operation.0.change(verify, jobs);
            return Ok(operation);
        }
        fs::create_dir_all(&self.0)?;
        let order = Order {
            source,
            destination,
            only: only.clone(),
            verify,
            jobs,
            started: journal::now(),
        };
        Journal::create(&self.0, random(), order).map(Operation)
    }

    /// It fails with [`ErrorKind::ResourceBusy`] if that copy is running right now.
    pub fn resume(&self, id: u64) -> io::Result<Operation> {
        Journal::open(&self.0, id).map(Operation)
    }

    /// Gives up on a copy. What it had already copied stays.
    pub fn forget(&self, id: u64) -> io::Result<()> {
        self.resume(id)?.0.remove()
    }
}

/// An unfinished copy that nobody else can touch while this exists.
pub struct Operation(Journal);

#[derive(Debug)]
pub enum Ran {
    /// There was nothing to pick up later, or not anymore.
    Finished(Summary),
    /// The rest can be picked up later. The error tells if that could not be written down properly;
    /// then it will take longer, because more files will be compared again.
    Halfway(Summary, Option<io::Error>),
    /// The drive is not here, and nothing was done.
    Missing(Side),
}

impl Operation {
    pub fn id(&self) -> u64 {
        self.0.id()
    }

    pub fn order(&self) -> &Order {
        self.0.order()
    }

    pub fn is_resumed(&self) -> bool {
        self.0.is_resumed()
    }

    /// Copies what is missing. The computer does not go to sleep in the meantime.
    pub fn run(
        self,
        control: &Control,
        progress: &Progress,
        judge: Option<&dyn Judge>,
        checkpoint: &dyn Checkpoint,
    ) -> Ran {
        let Order { source, destination, only, verify, jobs, .. } = self.0.order();
        let Some(source) = source.find() else { return Ran::Missing(Side::Source) };
        let Some(destination) = destination.find() else {
            return Ran::Missing(Side::Destination);
        };
        let _awake = Awake::new();
        let summary = copy(&Request {
            verify: *verify,
            only: only.as_deref(),
            jobs: *jobs,
            journal: Some(&self.0),
            judge,
            checkpoint,
            ..Request::new(&source, &destination, control, progress)
        });
        // A rejection may be about a source that is gone, but only if it was there before.
        let later = summary.is_halfway()
            || summary.worth_retrying
            || summary.rejected.is_some() && self.0.is_resumed();
        if !later {
            // At worst it will be offered again, and there will be nothing to do.
            let _ = self.0.remove();
            return Ran::Finished(summary);
        }
        // If the drive went away, the last files are in doubt, and so they must stay.
        let settled = if summary.lost.is_some() { Ok(()) } else { self.0.settle() };
        Ran::Halfway(summary, settled.err())
    }
}

/// Whether a copy could not begin because it is already running.
pub fn is_running(error: &io::Error) -> bool {
    error.kind() == ErrorKind::ResourceBusy
}
