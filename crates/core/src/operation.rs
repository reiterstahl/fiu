//! A copy from beginning to end, even if it takes several runs, several days or several letters.

use crate::awake::Awake;
use crate::checkpoint::Checkpoint;
use crate::control::Control;
use crate::copy::{
    Judge, Problem, Progress, Request, Side, Stage, Summary, Sums, Trouble, Unlisted, Unwanted,
    Verify, clean, copy, final_name, list_copy, moving, random,
};
use crate::journal::{self, Journal, Order, Reached};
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
    /// To take the originals away once everything is safe at the destination. Between two drives it
    /// is always verified.
    pub moves: bool,
    pub verify: Verify,
    pub jobs: usize,
}

/// A copy that did not get to the end.
#[derive(Clone, Debug)]
pub struct Unfinished {
    pub id: u64,
    pub order: Order,
    /// How far it was. `None` if it ended abruptly.
    pub reached: Option<Reached>,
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
            .filter_map(|id| {
                let (order, reached) = journal::peek(&self.0, id).ok()?;
                Some(Unfinished { id, order, reached })
            })
            .collect();
        found.sort_by_key(|unfinished| (unfinished.order.started, unfinished.id));
        Ok(found)
    }

    /// Goes on with the copy between those two places if it was left halfway, or begins a new one.
    pub fn begin(&self, wanted: &Wanted) -> io::Result<Operation> {
        let Wanted { source, destination, ref only, moves, verify, jobs } = *wanted;
        let verify = if moves { Verify::Blake3 } else { verify };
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
                && old.order.moves == moves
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
            moves,
            verify,
            jobs,
            sums: false,
            started: journal::now(),
        };
        Journal::create(&self.0, random(), order).map(Operation)
    }

    /// It fails with [`ErrorKind::ResourceBusy`] if that copy is running right now.
    pub fn resume(&self, id: u64) -> io::Result<Operation> {
        Journal::open(&self.0, id).map(Operation)
    }

    /// Writes down what was said about a copy that is not running. Without anything new to say it
    /// does nothing.
    pub fn note(&self, id: u64, unwanted: &Unwanted) -> io::Result<()> {
        if unwanted.has_news() {
            self.resume(id)?.note(unwanted);
        }
        Ok(())
    }

    /// Gives up on a copy. The files that had already arrived stay, and what was halfway is deleted if
    /// its drive is here. If it cannot be, the copy is not forgotten either.
    pub fn forget(&self, id: u64) -> io::Result<()> {
        let journal = self.resume(id)?.0;
        if let Some(destination) = journal.order().destination.find()
            && let Some(left) = clean(&journal, &destination).pop()
        {
            return Err(left.error);
        }
        journal.remove()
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

    /// Whether to leave a list with the SHA-256 of every file, once nothing is missing. Only what is
    /// verified has one.
    pub fn lists(&mut self, sums: bool) {
        self.0.lists(sums);
    }

    /// Copies what is missing. The computer does not go to sleep in the meantime.
    pub fn run(
        self,
        control: &Control,
        progress: &Progress,
        judge: Option<&dyn Judge>,
        checkpoint: &dyn Checkpoint,
    ) -> Ran {
        self.run_among(None, None, control, progress, judge, checkpoint)
    }

    /// The same, but trying only these out of what is missing. They are given from the root of the
    /// copy, as in [`Problem::relative`]. What the person says in `unwanted` counts at once, and is
    /// remembered.
    pub fn run_among(
        self,
        among: Option<&[PathBuf]>,
        unwanted: Option<&Unwanted>,
        control: &Control,
        progress: &Progress,
        judge: Option<&dyn Judge>,
        checkpoint: &dyn Checkpoint,
    ) -> Ran {
        // What was said another time counts even if nobody can change it now.
        let own = Unwanted::default();
        let unwanted = unwanted.unwrap_or(&own);
        unwanted.open(&self.0);
        let ran = self.go(among, unwanted, control, progress, judge, checkpoint);
        if !matches!(ran, Ran::Finished(_)) {
            unwanted.rest();
        }
        ran
    }

    /// Writes down what was said about a copy that has not begun.
    pub fn note(&self, unwanted: &Unwanted) {
        unwanted.open(&self.0);
        unwanted.rest();
    }

    fn go(
        mut self,
        among: Option<&[PathBuf]>,
        unwanted: &Unwanted,
        control: &Control,
        progress: &Progress,
        judge: Option<&dyn Judge>,
        checkpoint: &dyn Checkpoint,
    ) -> Ran {
        let Order { source, destination, only, moves, verify, jobs, sums, .. } =
            self.0.order().clone();
        let Some(source) = source.find() else { return Ran::Missing(Side::Source) };
        let Some(destination) = destination.find() else {
            return Ran::Missing(Side::Destination);
        };
        if self.0.is_leaving() && moving::is_gone(&source) {
            // It was cut right at the end.
            let _ = self.0.remove();
            return Ran::Finished(Summary::default());
        }
        let _awake = Awake::new();
        let request = Request {
            among,
            unwanted: Some(unwanted),
            verify,
            only: only.as_deref(),
            jobs,
            judge,
            checkpoint,
            ..Request::new(&source, &destination, control, progress)
        };
        let was_resumed = self.0.is_resumed();
        // Once the originals begin to go away, the list is already there.
        let sums = (sums && verify == Verify::Blake3 && !self.0.is_leaving()).then(Sums::default);
        let mut summary = {
            let request = Request { journal: Some(&self.0), sums: sums.as_ref(), ..request };
            moves.then(|| moving::rename(&request)).flatten().unwrap_or_else(|| copy(&request))
        };
        unwanted.close();
        // A rejection may be about a source that is gone, but only if it was there before.
        let is_later = |summary: &Summary| {
            summary.is_halfway()
                || summary.worth_retrying
                || summary.untried > 0
                || summary.rejected.is_some() && was_resumed
        };
        // Before any original goes away: if it fails, everything is still there to try again.
        if let Some(sums) = sums
            && !summary.renamed
            && summary.rejected.is_none()
            && !is_later(&summary)
        {
            let request = Request { journal: Some(&self.0), ..request };
            match list_copy(&request, sums) {
                Ok((list, unlisted)) => (summary.list, summary.unlisted) = (list, unlisted),
                Err(_) if control.is_cancelled() => {}
                Err(Unlisted::Lost) => summary.lost = Some(Side::Destination),
                Err(Unlisted::Silent) => summary.silent = Some(Side::Destination),
                Err(Unlisted::Failed(error)) => {
                    summary.errors += 1;
                    summary.worth_retrying = true;
                    let trouble = Trouble::Failed { stage: Stage::WritingList, error };
                    let path = self.0.order().destination.shown.clone();
                    summary.problems.push(Problem { path, relative: None, trouble }.into());
                }
            }
            summary.cancelled |= control.is_cancelled() && summary.list.is_none();
        }
        if !is_later(&summary) {
            // Nobody will come back for what was being kept, so it cannot stay there unnoticed.
            for left in clean(&self.0, &destination) {
                summary.errors += 1;
                summary.worth_retrying = true;
                let trouble = Trouble::Leftover(left.error);
                let problem = Problem { path: left.path, relative: None, trouble };
                summary.problems.push(problem.into());
            }
        }
        if moves && !summary.renamed && summary.is_all_there() {
            // Nothing is deleted without having written down what for.
            self.0.leave();
            if let Err(error) = self.0.settle(self.reached(progress), true) {
                return Ran::Halfway(summary, Some(error));
            }
            self.0 = match self.0.reread() {
                Ok(journal) => journal,
                Err(error) => return Ran::Halfway(summary, Some(error)),
            };
            summary = moving::take_away(&request, &self.0, summary);
        }
        if !is_later(&summary) {
            // At worst it will be offered again, and there will be nothing to do.
            let _ = self.0.remove();
            return Ran::Finished(summary);
        }
        // If the drive went away, the last files are in doubt, and so they must stay.
        let settled =
            self.0.settle(self.reached(progress), summary.lost.or(summary.silent).is_none());
        Ran::Halfway(summary, settled.err())
    }

    fn reached(&self, progress: &Progress) -> Reached {
        let now = progress.look();
        let mut reached = Reached {
            done: now.safe_bytes(),
            total: if now.all_found { now.found_bytes } else { 0 },
            files: now.published_files + now.confirmed_files,
            at: journal::now(),
        };
        // It may have stopped before going through everything that earlier runs had done. The rest is
        // still there, as far as anybody knows.
        if let Some(before) = self.0.reached()
            && (reached.total == 0 || reached.total == before.total)
        {
            reached.total = before.total;
            let (files, bytes) = progress.counted_again();
            let new = reached.done - now.confirmed_bytes;
            reached.done = reached.done.max(before.done.saturating_sub(bytes) + new);
            reached.files =
                reached.files.max(before.files.saturating_sub(files) + now.published_files);
        }
        reached
    }
}

/// Whether a copy could not begin because it is already running.
pub fn is_running(error: &io::Error) -> bool {
    error.kind() == ErrorKind::ResourceBusy
}
