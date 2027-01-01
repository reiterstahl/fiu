//! Copies a folder with everything in it.
//!
//! One thread walks the source, creates the folders and puts files in a queue with little room. A
//! fixed group of workers copies them, one file each. Memory depends on how deep the tree is and on
//! the size of the queue, not on how many files there are.
//!
//! Every folder stays open, without permission to rename or delete it, until its last file is done.
//! Nobody can replace it with a link that leads somewhere else in the meantime.

use super::file::{self, BIG, Seen, copy_located, copy_one, failed, final_name, is_present};
use super::patience::{self, ask, let_go};
use super::report::{
    MAX_PROBLEMS, Problem, Rejection, Report, Side, Stage, Stay, Summary, Trouble,
};
use super::unwanted::Errand;
use super::{Away, Clash, Decision, Doing, Judge, Leftover, Naming, Outcome, Request, Verify};
use crate::cloud;
use crate::journal::Resolved;
use crate::volume::{self, real_path};
use crate::win32::{self, Identity};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, ReadDir};
use std::io::{self, ErrorKind};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

/// Files waiting for a worker.
pub const QUEUE: usize = 128;

/// Windows keeps these at the root of a drive for itself.
const SYSTEM_FOLDERS: [&str; 2] = ["$RECYCLE.BIN", "System Volume Information"];

/// Copies a file, or a folder with everything in it.
///
/// The content of a folder goes directly inside the destination, which may already exist: what is
/// there stays, and only what is missing is added.
pub fn copy(request: &Request) -> Summary {
    let record = Record::new(request, Summary::default());
    // Links count as what they are, not as what they point to.
    let found = file::metadata(request, Side::Source, request.source);
    if found.is_ok_and(|found| found.is_dir()) {
        match locate(request) {
            Ok(root) => {
                record.drives(&root.source_path, &root.destination_path);
                record.roots(&root.source_path, &root.destination_path);
                if let Ok(identity) = win32::identity(&root.destination) {
                    let _ = record.destination.set(identity);
                }
                if !root.is_new {
                    record.sweep(&root.destination_path, Some(Path::new("")));
                }
                let destination = root.destination_path.clone();
                copy_tree(request, root, &record);
                // After this, the journal may be gone.
                if request.verify == Verify::Blake3
                    && let Err(error) = settle_drive(request, &destination)
                {
                    record.failed(&destination, Stage::Flushing, error);
                }
            }
            Err(Outcome::Rejected { path, reason }) => record.reject(&path, reason),
            Err(outcome) => record.file(Report { outcome, leftover: None }),
        }
    } else {
        let mut away = None;
        if let Ok(found) = fs::metadata(request.source) {
            request.progress.found(found.len());
            if cloud::is_away(&found) {
                request.progress.away(found.len());
                away = Some(Away::new(request.progress, found.len()));
            }
        }
        let request = &Request { away: away.as_ref(), ..*request };
        request.progress.all_found();
        let report = match file::locate(request) {
            Ok((source, destination)) => {
                record.drives(&source, &destination);
                if let Some(folder) = destination.parent() {
                    record.sweep(folder, None);
                }
                copy_located(request, &source, &destination)
            }
            Err(outcome) => Report { outcome, leftover: None },
        };
        match report {
            Report { outcome: Outcome::Rejected { path, reason }, .. } => {
                record.reject(&path, reason)
            }
            report => record.file(report),
        }
    }
    record.end()
}

/// What is written on exFAT has no name until its root is sent to the drive.
fn settle_drive(request: &Request, destination: &Path) -> io::Result<()> {
    let destination = destination.to_owned();
    ask(request, Side::Destination, move || volume::settle(&destination))
}

/// The roots, checked, with the destination already created.
fn locate(request: &Request) -> Result<Folder, Outcome> {
    let full = |path: &Path| {
        let bad = |_| Outcome::Rejected { path: path.to_owned(), reason: Rejection::BadName };
        std::path::absolute(path).map_err(bad)
    };
    let reject = |path: &Path, reason| Outcome::Rejected { path: path.to_owned(), reason };

    let wanted = full(request.source)?;
    let at_source = failed(Stage::OpeningSource, &wanted);
    let (metadata, source) = hold_source(request, &wanted).map_err(&at_source)?;
    if is_link(&metadata) {
        return Err(reject(&wanted, Rejection::SourceIsLink));
    }
    let source_path = real_path(&wanted).map_err(&at_source)?;

    let wanted = full(request.destination)?;
    let at_destination = failed(Stage::CheckingDestination, &wanted);
    let (base, missing) = nearest(&wanted)?;
    if !fs::metadata(&base).map_err(&at_destination)?.is_dir() {
        return Err(reject(&base, Rejection::DestinationIsFile));
    }
    if overlaps(request, &source_path, &base, missing.is_empty())? {
        return Err(reject(&wanted, Rejection::Overlap));
    }
    let created = !missing.is_empty();
    let mut destination_path = base;
    destination_path.extend(&missing);
    if created && let Some(journal) = request.journal {
        journal.folder(Path::new(""));
    }
    fs::create_dir_all(&destination_path).map_err(&at_destination)?;
    let destination = win32::open_folder(&destination_path)
        .and_then(|folder| if is_link(&folder.metadata()?) { Err(link()) } else { Ok(folder) })
        .map_err(&at_destination)?;
    // The root of a drive is hidden and belongs to the system. An ordinary folder should not be.
    let ours = created || is_ours(request, Path::new(""));
    // And the folder that receives a selection has nothing to do with the one it comes from.
    let whole = request.only.is_none() && source_path.file_name().is_some();
    let dress = (ours && whole).then_some(metadata);
    Ok(Folder {
        source_path,
        destination_path,
        relative: PathBuf::new(),
        source,
        destination,
        is_new: created,
        dress,
        touched: AtomicBool::new(created || request.resumed().is_some()),
        parent: None,
    })
}

/// Whether an earlier run created that folder, and its original still has the dates that it had. It
/// loses them as soon as something is taken away from it.
fn is_ours(request: &Request, relative: &Path) -> bool {
    !request.was_leaving() && request.resumed().is_some_and(|it| it.knows_folder(relative))
}

/// What exists of a destination, by its real path, and the names that would have to be created.
pub(super) fn nearest(wanted: &Path) -> Result<(PathBuf, Vec<OsString>), Outcome> {
    // A root such as `E:\` has no name to check.
    let wanted = if wanted.file_name().is_some() {
        final_name(&wanted.components().collect::<PathBuf>())?
    } else {
        wanted.to_owned()
    };
    let at_destination = failed(Stage::CheckingDestination, &wanted);
    let mut base = wanted.as_path();
    let mut missing = Vec::new();
    loop {
        match real_path(base) {
            Ok(real) => {
                missing.reverse();
                return Ok((real, missing));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let (Some(folder), Some(name)) = (base.parent(), base.file_name()) else {
                    return Err(at_destination(e));
                };
                missing.push(name.to_owned());
                base = folder;
            }
            Err(e) => return Err(at_destination(e)),
        }
    }
}

/// Whether a folder would go inside itself, or the other way around. `base` is what exists of the
/// destination, and `is_whole` says if that is all of it.
pub(super) fn overlaps(
    request: &Request,
    source: &Path,
    base: &Path,
    is_whole: bool,
) -> Result<bool, Outcome> {
    let at_source = failed(Stage::OpeningSource, source);
    let at_destination = failed(Stage::CheckingDestination, base);
    let source_identity = identity_of(source).map_err(&at_source)?;
    let Some(only) = request.only else {
        return Ok(is_inside(base, source_identity).map_err(&at_destination)?
            || is_whole && {
                let identity = identity_of(base).map_err(&at_destination)?;
                is_inside(source, identity).map_err(&at_source)?
            });
    };
    // The rest of the source does not matter: it is fine to copy one folder next to another.
    let mut overlaps = is_whole && identity_of(base).map_err(&at_destination)? == source_identity;
    for path in only.iter().map(|name| source.join(name)) {
        // What is not a folder, or cannot be opened, is reported when its turn comes.
        if fs::symlink_metadata(&path).is_ok_and(|found| found.is_dir() && !is_link(&found))
            && let Ok(identity) = identity_of(&path)
        {
            overlaps |= is_inside(base, identity).map_err(&at_destination)?;
        }
    }
    Ok(overlaps)
}

fn link() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "somebody replaced the folder with a link")
}

/// A folder on both sides, held in place until the last reference goes away.
struct Folder {
    source_path: PathBuf,
    destination_path: PathBuf,
    /// What comes after the roots.
    relative: PathBuf,
    source: File,
    destination: File,
    /// This run created it, so nothing else should be in it.
    is_new: bool,
    /// Whose dates and attributes it gets once it is full. Folders that we did not create, in this
    /// run or in an earlier one, keep theirs.
    dress: Option<Metadata>,
    /// Something new has its name in it, or may have since an earlier run.
    touched: AtomicBool,
    parent: Option<Arc<Folder>>,
}

struct Job {
    folder: Arc<Folder>,
    name: OsString,
    size: u64,
    /// It is only in the cloud.
    is_away: bool,
}

impl Job {
    /// Where it is, from the root of the copy.
    fn relative(&self) -> PathBuf {
        self.folder.relative.join(&self.name)
    }
}

/// How many big files are written at once. More are not faster.
const WRITTEN_AT_ONCE: usize = 2;
/// The same, counting also the ones that are being read back. While those are checked others are
/// written, or the drive would do only one of the two things at a time. All of them would be halfway
/// if the power went out.
const BIG_AT_ONCE: usize = 4;

/// Where big files wait for their turn, while the small ones go on.
#[derive(Default)]
struct Turns {
    /// How many are being written, and how many there are in all.
    taken: Mutex<(usize, usize)>,
    freed: Condvar,
}

/// The turn of a big file. It is over once this goes away.
pub(super) struct Turn<'a> {
    turns: &'a Turns,
    is_written: AtomicBool,
}

impl Turns {
    fn take(&self) -> Turn<'_> {
        let full = |&mut (written, all): &mut (usize, usize)| {
            written >= WRITTEN_AT_ONCE || all >= BIG_AT_ONCE
        };
        let taken = self.freed.wait_while(self.lock(), full);
        let mut taken = taken.unwrap_or_else(PoisonError::into_inner);
        *taken = (taken.0 + 1, taken.1 + 1);
        Turn { turns: self, is_written: AtomicBool::new(false) }
    }

    fn lock(&self) -> MutexGuard<'_, (usize, usize)> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Turn<'_> {
    /// All of it is on the drive. Another one may be written while this one is read back.
    pub fn written(&self) {
        if !self.is_written.swap(true, Ordering::Relaxed) {
            self.turns.lock().0 -= 1;
            self.turns.freed.notify_one();
        }
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.written();
        self.turns.lock().1 -= 1;
        self.turns.freed.notify_one();
    }
}

/// Copies everything, and then whatever was taken out and put back after its turn.
fn copy_tree(request: &Request, root: Folder, record: &Record) {
    go_through(request, root, None, record);
    let Some(unwanted) = request.unwanted else { return };
    // They were asked for right now, whatever this run was about.
    let request = &Request { among: None, ..*request };
    while !record.is_over()
        && let Some(errand) = unwanted.errand()
    {
        match locate(request) {
            Ok(root) => {
                // What receives a selection was never ours.
                let root = if request.only.is_none() { like_before(root) } else { root };
                go_through(request, root, Some(&errand), record);
            }
            Err(outcome) => {
                record.outcome(outcome);
                return;
            }
        }
    }
}

/// If this run created that folder, it has the dates of its original, and has to keep them.
fn like_before(mut folder: Folder) -> Folder {
    let looks = |folder: &File| folder.metadata();
    if folder.dress.is_none()
        && let (Ok(source), Ok(there)) = (looks(&folder.source), looks(&folder.destination))
        && win32::has_dates_of(&there, &source)
    {
        folder.dress = Some(source);
    }
    folder
}

fn go_through(request: &Request, root: Folder, errand: Option<&Errand>, record: &Record) {
    let (sender, receiver) = sync_channel(QUEUE);
    // Only the workers keep the receiver. If they all died, sending would fail instead of waiting
    // forever.
    let receiver = Arc::new(Mutex::new(receiver));
    let (ask, asked) = channel();
    let turns = Turns::default();
    let turns = &turns;
    thread::scope(|scope| {
        // It has no limit: while somebody makes up their mind, the rest has to go on.
        if let Some(judge) = request.judge {
            scope.spawn(move || settle(request, judge, &asked, record));
        }
        for _ in 0..request.jobs.max(1) {
            let receiver = Arc::clone(&receiver);
            let ask = request.judge.map(|_| ask.clone());
            scope.spawn(move || work(request, &receiver, turns, ask, record));
        }
        drop((receiver, ask));
        walk(request, root, errand, &sender, record);
        drop(sender);
    });
}

fn work(
    request: &Request,
    jobs: &Mutex<Receiver<Job>>,
    turns: &Turns,
    ask: Option<Sender<Job>>,
    record: &Record,
) {
    loop {
        let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(job) = job else { return };
        let away = job.is_away.then(|| Away::new(request.progress, job.size));
        // After cancelling, the queue still has to be emptied: the walker may be waiting for room.
        if !record.is_over() {
            let relative = job.relative();
            let request = &request.about(&relative, away.as_ref());
            if request.is_dropped() {
                record.dropped(&relative, job.size);
                finish(job.folder, record);
                continue;
            }
            // Somebody already decided about this one, in an earlier run.
            let resolved = request.resumed().and_then(|journal| journal.resolved(&relative));
            if let Some(Resolved::Skipped) = resolved {
                record.skipped(job.size);
            } else {
                let name = match &resolved {
                    Some(Resolved::Kept(name)) => name,
                    _ => &job.name,
                };
                let source = job.folder.source_path.join(&job.name);
                let destination = job.folder.destination_path.join(name);
                if let Some(among) = request.among
                    && !among.iter().any(|path| relative.starts_with(path))
                    && !request.unwanted.is_some_and(|unwanted| unwanted.is_back(&relative))
                    // What is there only has to be confirmed.
                    && !request.resumed().is_some_and(|journal| journal.knows_file(&relative))
                {
                    request.progress.left(job.size);
                    record.lock().untried += 1;
                    finish(job.folder, record);
                    continue;
                }
                let may_exist = !job.folder.is_new;
                let turn = (job.size >= BIG).then(|| {
                    let _waiting =
                        request.progress.follow(&source, request.current, job.size, Doing::Waiting);
                    turns.take()
                });
                if job.size >= BIG && record.is_over() {
                    // It ended while this one was waiting.
                    finish(job.folder, record);
                    continue;
                }
                let report = copy_one(
                    request,
                    &source,
                    &destination,
                    &relative,
                    may_exist,
                    None,
                    turn.as_ref(),
                );
                if let (Outcome::Conflict { .. }, Some(ask)) = (&report.outcome, &ask) {
                    // It only fails if that thread died, and then the panic is on its way.
                    let _ = ask.send(job);
                    continue;
                }
                record.of(&job, report);
            }
        }
        finish(job.folder, record);
    }
}

/// Asks about each clash, one by one, and does as told.
fn settle(request: &Request, judge: &dyn Judge, clashes: &Receiver<Job>, record: &Record) {
    let mut asking = true;
    for job in clashes {
        if asking && !record.is_over() {
            asking = resolve(request, judge, &job, record);
        }
        if !asking {
            // Nobody answered. It is not a refusal, so it will be asked again.
            record.lock().cancelled = true;
        }
        finish(job.folder, record);
    }
}

/// Returns whether to go on asking.
fn resolve(request: &Request, judge: &dyn Judge, job: &Job, record: &Record) -> bool {
    let relative = job.relative();
    // It stopped being waited for when it was left for later.
    let away = job.is_away.then(|| {
        request.progress.away(job.size);
        Away::new(request.progress, job.size)
    });
    let request = &request.about(&relative, away.as_ref());
    if request.is_dropped() {
        record.dropped(&relative, job.size);
        return true;
    }
    let source = job.folder.source_path.join(&job.name);
    let destination = job.folder.destination_path.join(&job.name);
    let copy_to = |to: &Path, seen: Option<&Seen>| {
        copy_one(request, &source, to, &relative, true, seen, None)
    };
    let done = |report: Report| {
        record.of(job, report);
        true
    };
    // It goes around again only if somebody changes things in the meantime.
    loop {
        let seen = match Seen::at(request, Side::Destination, &destination) {
            Ok(Some(seen)) if seen.is_link() => {
                record.unsuitable(&destination, Rejection::DestinationIsLink);
                request.progress.left(job.size);
                return true;
            }
            Ok(Some(seen)) if seen.metadata.is_dir() => {
                record.unsuitable(&destination, Rejection::DestinationIsFolder);
                request.progress.left(job.size);
                return true;
            }
            Ok(Some(seen)) => seen,
            Ok(None) => match copy_to(&destination, None) {
                Report { outcome: Outcome::Conflict { .. }, leftover: None } => continue,
                report => return done(report),
            },
            Err(outcome) => return done(Report { outcome, leftover: None }),
        };
        let arriving = match file::look(request, &source, &seen) {
            Ok((_, true)) => Err(file::rejected(&destination, Rejection::SameFile)),
            Ok((metadata, false)) => Ok(metadata),
            Err(outcome) => Err(outcome),
        };
        let arriving = match arriving {
            Ok(metadata) => metadata,
            Err(outcome) => return done(Report { outcome, leftover: None }),
        };
        let path = record.shown(&destination);
        let from = record.shown(&source);
        let free = |naming| free_name(request, &job.folder.destination_path, &job.name, naming);
        let clash = Clash {
            path: &path,
            source: &from,
            arriving: &arriving,
            there: &seen.metadata,
            free_name: &|naming| free(naming).ok(),
        };
        match judge.decide(&clash) {
            None => return false,
            Some(Decision::Skip) => {
                if let Some(journal) = request.journal {
                    journal.skipped(&relative);
                }
                record.skipped(job.size);
                return true;
            }
            Some(Decision::Replace) => match copy_to(&destination, Some(&seen)) {
                Report { outcome: Outcome::Conflict { .. }, leftover: None } => {}
                report => return done(report),
            },
            Some(Decision::KeepBoth(naming)) => loop {
                let name = match free(naming) {
                    Ok(name) => name,
                    Err(outcome) => return done(Report { outcome, leftover: None }),
                };
                // Written down before, or a cut right after publishing would end in a third one.
                if let Some(journal) = request.journal {
                    journal.kept(&relative, &name);
                }
                match copy_to(&job.folder.destination_path.join(&name), None) {
                    // Somebody took it in the meantime.
                    Report { outcome: Outcome::Conflict { .. }, leftover: None } => {}
                    report => return done(report),
                }
            },
        }
    }
}

/// The first name that nobody has in that folder.
pub(super) fn free_name(
    request: &Request,
    folder: &Path,
    name: &OsStr,
    naming: Naming,
) -> Result<OsString, Outcome> {
    let mut names = naming.names(name);
    loop {
        let name = names.next().unwrap_or_default();
        // A drive that went away has no free names: it is not a reason to go on looking.
        if Seen::at(request, Side::Destination, &folder.join(&name))?.is_none() {
            return Ok(name);
        }
    }
}

/// A name with what it is.
pub(super) type Entry = (OsString, io::Result<Metadata>);

/// How many names are asked for at once.
const NAMES: usize = 256;

/// What is inside a folder. An error between names means that the rest is unknown.
pub(super) struct Entries<'a> {
    request: &'a Request<'a>,
    /// The next ones, from the last to the first.
    ready: Vec<io::Result<Entry>>,
    /// `None` when there are no more.
    rest: Option<ReadDir>,
}

impl<'a> Entries<'a> {
    pub fn all(request: &'a Request<'a>, folder: &Path) -> io::Result<Self> {
        let folder = folder.to_owned();
        let rest = ask(request, Side::Source, move || fs::read_dir(folder))?;
        Ok(Self { request, ready: Vec::new(), rest: Some(rest) })
    }

    pub fn chosen(request: &'a Request<'a>, folder: &Path, only: &[OsString]) -> Self {
        let look = |name: &OsString| {
            Ok((name.clone(), file::metadata(request, Side::Source, &folder.join(name))))
        };
        Self { request, ready: only.iter().rev().map(look).collect(), rest: None }
    }
}

impl Iterator for Entries<'_> {
    type Item = io::Result<Entry>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.ready.is_empty()
            && let Some(mut rest) = self.rest.take()
        {
            let asked = ask(self.request, Side::Source, move || {
                let more = rest.by_ref().take(NAMES);
                let mut names: Vec<_> = more
                    .map(|entry| entry.map(|entry| (entry.file_name(), entry.metadata())))
                    .collect();
                names.reverse();
                Ok((names, rest))
            });
            match asked {
                Ok((names, rest)) => {
                    self.rest = (!names.is_empty()).then_some(rest);
                    self.ready = names;
                }
                Err(error) => return Some(Err(error)),
            }
        }
        self.ready.pop()
    }
}

/// Goes through the source, one folder open per level.
///
/// With an errand, only for what it says.
fn walk(
    request: &Request,
    root: Folder,
    errand: Option<&Errand>,
    jobs: &SyncSender<Job>,
    record: &Record,
) {
    let mut open: Vec<(Arc<Folder>, Entries)> = Vec::new();
    // What the disk could not read the other time goes last, or it would be in the way again.
    let mut troubled = Vec::new();
    let enter = |folder: Folder, only: Option<&[OsString]>, open: &mut Vec<_>| {
        let folder = Arc::new(folder);
        let entries = match only {
            Some(only) => Ok(Entries::chosen(request, &folder.source_path, only)),
            None => Entries::all(request, &folder.source_path),
        };
        match entries {
            Ok(entries) => open.push((folder, entries)),
            Err(error) => {
                record.failed(&folder.source_path, Stage::Listing, error);
                finish(folder, record);
            }
        }
    };
    enter(root, request.only, &mut open);
    while let Some((folder, entries)) = open.last_mut() {
        if record.is_over() {
            break;
        }
        let (name, found) = match entries.next() {
            Some(Ok(entry)) => entry,
            other => {
                if let Some(Err(error)) = other {
                    // The rest of this folder is unknown.
                    record.failed(&folder.source_path, Stage::Listing, error);
                }
                if let Some((folder, _)) = open.pop() {
                    finish(folder, record);
                }
                continue;
            }
        };
        let path = folder.source_path.join(&name);
        let relative = folder.relative.join(&name);
        let found = match found {
            Ok(found) => found,
            Err(e) if e.kind() == ErrorKind::NotFound && request.was_leaving() => continue,
            Err(error) => {
                record.failed(&path, Stage::Listing, error);
                continue;
            }
        };
        let is_folder = found.is_dir() && !is_link(&found);
        if let Some(errand) = errand
            && !if is_folder {
                errand.is_for_folder(&relative)
            } else {
                errand.is_for_file(&relative)
            }
        {
            continue;
        }
        if let Some(unwanted) = request.unwanted
            && unwanted.is_out(&relative)
            && !(is_folder && unwanted.is_split(&relative))
        {
            match errand {
                // The rest of that folder may have arrived already.
                Some(errand) => errand.at(&relative).into_iter().for_each(|it| unwanted.pass(it)),
                None => unwanted.pass(&relative),
            }
            continue;
        }
        if is_link(&found) {
            record.unsuitable(&path, Rejection::SourceIsLink);
        } else if is_folder {
            if is_system(&folder.source_path, &name) {
                let path = record.shown(&path);
                record.lock().left_out.push(path);
                continue;
            }
            let folder = Arc::clone(folder);
            if let Some(child) = create(&folder, &path, &name, record) {
                let child = if errand.is_some() { like_before(child) } else { child };
                enter(child, None, &mut open);
            }
        } else {
            let (size, is_away) = (found.len(), cloud::is_away(&found));
            request.progress.found(size);
            if let Some(unwanted) = request.unwanted {
                unwanted.ledger().found(&relative, size);
            }
            if is_away {
                request.progress.away(size);
            }
            let job = Job { folder: Arc::clone(folder), name, size, is_away };
            if request.resumed().is_some_and(|it| it.is_troubled(&relative)) {
                troubled.push(job);
                continue;
            }
            // It only fails if every worker died, and then the panic is on its way.
            if jobs.send(job).is_err() {
                break;
            }
        }
    }
    // Deepest first, so that each one can let go of its parent.
    while let Some((folder, _)) = open.pop() {
        finish(folder, record);
    }
    request.progress.all_found();
    for job in troubled {
        // The workers know what to do with it, even if everything is over.
        let _ = jobs.send(job);
    }
}

/// Whether it is one of Windows' own folders, given the one that holds it.
pub(super) fn is_system(folder: &Path, name: &OsStr) -> bool {
    folder.parent().is_none() && SYSTEM_FOLDERS.iter().any(|own| name.eq_ignore_ascii_case(own))
}

/// Opens a folder of the source and its pair in the destination, which it creates if needed.
fn create(
    parent: &Arc<Folder>,
    source_path: &Path,
    name: &OsString,
    record: &Record,
) -> Option<Folder> {
    let destination_path = parent.destination_path.join(name);
    let relative = parent.relative.join(name);
    let request = record.request;
    let (metadata, source) = match hold_source(request, source_path) {
        Ok((metadata, _)) if is_link(&metadata) => {
            record.unsuitable(source_path, Rejection::SourceIsLink);
            return None;
        }
        Ok(pair) => pair,
        Err(error) => {
            record.failed(source_path, Stage::OpeningSource, error);
            return None;
        }
    };
    // Written down before, or an abrupt end right after creating it would leave it with the wrong
    // dates forever.
    if let Some(journal) = request.journal
        && file::metadata(request, Side::Destination, &destination_path)
            .is_err_and(|e| e.kind() == ErrorKind::NotFound)
    {
        journal.folder(&relative);
    }
    // Through the network there may be no way to know beforehand that the destination is in here.
    if win32::identity(&source).is_ok_and(|it| Some(&it) == record.destination.get()) {
        record.unsuitable(source_path, Rejection::Overlap);
        return None;
    }
    let path = destination_path.clone();
    let made = ask(request, Side::Destination, move || {
        let is_new = match fs::create_dir(&path) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
            made => made.map(|()| true)?,
        };
        let opened = win32::open_folder(&path).and_then(|it| Ok((it.metadata()?, it)));
        Ok((is_new, opened))
    });
    let (is_new, opened) = match made {
        Ok((is_new, opened)) => (is_new, opened),
        Err(error) => (false, Err(error)),
    };
    if is_new {
        parent.touched.store(true, Ordering::Relaxed);
    }
    let destination = match opened {
        Ok((metadata, _)) if is_link(&metadata) => {
            record.unsuitable(&destination_path, Rejection::DestinationIsLink);
            return None;
        }
        Ok((metadata, _)) if !metadata.is_dir() => {
            record.unsuitable(&destination_path, Rejection::DestinationIsFile);
            return None;
        }
        Ok((_, folder)) => folder,
        Err(error) => {
            record.failed(&destination_path, Stage::CheckingDestination, error);
            return None;
        }
    };
    if !is_new {
        record.sweep(&destination_path, Some(&relative));
    }
    let resumed = record.request.resumed();
    let ours = is_new || is_ours(record.request, &relative);
    Some(Folder {
        source_path: source_path.to_owned(),
        destination_path,
        relative,
        source,
        destination,
        is_new,
        dress: ours.then_some(metadata),
        touched: AtomicBool::new(resumed.is_some()),
        parent: Some(Arc::clone(parent)),
    })
}

/// Lets go of a folder. The last one to do it sets its dates, which until then change with every
/// file, sends the new names to the drive, and then lets go of the folder above.
fn finish(folder: Arc<Folder>, record: &Record) {
    let mut next = Some(folder);
    while let Some(folder) = next.and_then(Arc::into_inner) {
        let request = record.request;
        let Folder { source, destination, dress, touched, parent, destination_path, .. } = folder;
        let_go(request, source);
        next = parent;
        // One time per folder is enough: what each file holds is already on the drive.
        let flushes = request.verify == Verify::Blake3 && touched.load(Ordering::Relaxed);
        let finished = ask(request, Side::Destination, move || {
            let dressed = dress.map_or(Ok(()), |like| {
                let (created, written) = (Some(like.creation_time()), Some(like.last_write_time()));
                let attributes = Some(win32::plain_attributes(&like));
                win32::dress(&destination, created, written, attributes)
            });
            let flushed = if flushes { win32::flush_folder(&destination) } else { Ok(()) };
            Ok([(Stage::FinishingFolder, dressed), (Stage::Flushing, flushed)])
        });
        match finished {
            Ok(results) => {
                for (stage, result) in results {
                    if let Err(error) = result {
                        record.failed(&destination_path, stage, error);
                    }
                }
            }
            Err(error) => record.failed(&destination_path, Stage::FinishingFolder, error),
        }
    }
}

/// Opens a folder of the source so that nobody can rename or delete it.
fn open_source(path: &Path) -> io::Result<File> {
    File::options()
        // Without asking to list it, Windows would not hold it in place.
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// The same, without waiting forever, and what it is like.
fn hold_source(request: &Request, path: &Path) -> io::Result<(Metadata, File)> {
    let path = path.to_owned();
    ask(request, Side::Source, move || {
        let folder = open_source(&path)?;
        Ok((folder.metadata()?, folder))
    })
}

pub(super) fn is_link(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn identity_of(folder: &Path) -> io::Result<Identity> {
    let folder =
        File::options().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(folder)?;
    win32::identity(&folder)
}

/// Whether a real path is the folder with that identity, or is somewhere inside it.
fn is_inside(path: &Path, folder: Identity) -> io::Result<bool> {
    for ancestor in path.ancestors() {
        if identity_of(ancestor)? == folder {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Where everybody writes down what happened.
pub(super) struct Record<'a> {
    request: &'a Request<'a>,
    summary: Mutex<Summary>,
    /// The start of the real paths of the source and the destination, and how a person knows them.
    drives: OnceLock<[(PathBuf, PathBuf); 2]>,
    /// The real paths of both folders, when copying one.
    roots: OnceLock<[PathBuf; 2]>,
    lost: AtomicBool,
    /// The folder where everything goes.
    destination: OnceLock<Identity>,
}

impl<'a> Record<'a> {
    pub fn new(request: &'a Request<'a>, summary: Summary) -> Self {
        Self {
            request,
            summary: Mutex::new(summary),
            drives: OnceLock::new(),
            roots: OnceLock::new(),
            lost: AtomicBool::new(false),
            destination: OnceLock::new(),
        }
    }

    pub fn end(self) -> Summary {
        self.summary.into_inner().unwrap_or_else(PoisonError::into_inner)
    }

    /// The request makes no sense.
    pub fn reject(&self, path: &Path, reason: Rejection) {
        self.lock().rejected = Some((self.shown(path), reason));
    }

    pub fn roots(&self, source: &Path, destination: &Path) {
        let _ = self.roots.set([source, destination].map(Path::to_owned));
    }

    pub fn cancel(&self) {
        self.lock().cancelled = true;
    }

    /// Something changed its place inside its drive.
    pub fn renamed(&self, bytes: u64) {
        let mut summary = self.lock();
        summary.published += 1;
        summary.bytes += bytes;
    }

    pub fn removed(&self) {
        self.lock().removed += 1;
    }

    /// Its copy arrived, but the original is not deleted.
    pub fn stays(&self, path: &Path, why: Stay) {
        // Without its drive, a copy looks just like one that somebody deleted.
        if self.is_lost() {
            return;
        }
        self.lock().worth_retrying |= why == Stay::Changed;
        self.error(path, Trouble::Stays(why));
    }

    pub fn outcome(&self, outcome: Outcome) {
        self.file(Report { outcome, leftover: None });
    }

    fn lock(&self) -> MutexGuard<'_, Summary> {
        self.summary.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From here on, a problem may mean that one of the drives went away.
    pub fn drives(&self, source: &Path, destination: &Path) {
        self.request.progress.drives(source, destination);
        let _ = self.drives.set([source, destination].map(|path| {
            let root = volume::root(path);
            (root.to_owned(), volume::friendly(root))
        }));
    }

    /// Notices that a drive is gone, instead of blaming every file that was left.
    pub fn is_lost(&self) -> bool {
        if self.lost.load(Ordering::Relaxed) {
            return true;
        }
        let Some([source, destination]) = self.drives.get() else { return false };
        let is_there = |root: &Path| is_present(self.request, root);
        let side = match (is_there(&source.0), is_there(&destination.0)) {
            (true, true) => return false,
            (_, false) => Side::Destination,
            (false, true) => Side::Source,
        };
        self.lock().lost = Some(side);
        self.lost.store(true, Ordering::Relaxed);
        true
    }

    /// Whether there is no point in starting another file.
    pub fn is_over(&self) -> bool {
        if self.request.cancelled() {
            self.lock().cancelled = true;
            return true;
        }
        self.lost.load(Ordering::Relaxed)
    }

    /// The path as the person knows it. The names were taken when both drives were there.
    pub fn shown(&self, path: &Path) -> PathBuf {
        for (real, known) in self.drives.get().into_iter().flatten() {
            if let Ok(rest) = path.strip_prefix(real) {
                return if rest.as_os_str().is_empty() { known.clone() } else { known.join(rest) };
            }
        }
        volume::friendly(path)
    }

    /// What both sides have in common of a real path, if it is about something in particular.
    fn relative(&self, path: &Path) -> Option<PathBuf> {
        let rest = self.roots.get()?.iter().find_map(|root| path.strip_prefix(root).ok())?;
        (!rest.as_os_str().is_empty()).then(|| rest.to_owned())
    }

    /// Cleans what an abrupt end left in a folder of the destination.
    fn sweep(&self, folder: &Path, relative: Option<&Path>) {
        if let Some(journal) = self.request.resumed() {
            for left in file::sweep(self.request, folder, relative, journal) {
                self.leftover(left);
            }
        }
    }

    fn leftover(&self, left: Leftover) {
        // When the drive comes back, the next run will find it.
        if self.is_lost() && self.request.journal.is_some() {
            return;
        }
        self.lock().worth_retrying = true;
        self.error(&left.path, Trouble::Leftover(left.error));
    }

    /// The end of a file that came from the walk.
    fn of(&self, job: &Job, report: Report) {
        if matches!(report.outcome, Outcome::Cancelled) && !self.request.control.is_cancelled() {
            // Only this one was. It may have been put back since then, and then it goes at the end.
            self.dropped(&job.relative(), job.size);
            if let Some(left) = report.leftover {
                self.leftover(left);
            }
            return;
        }
        let arrives = match report.outcome {
            Outcome::Published { .. } => {
                job.folder.touched.store(true, Ordering::Relaxed);
                true
            }
            Outcome::Confirmed { .. } | Outcome::Cancelled => true,
            Outcome::Failed { ref error, ref path, .. } => {
                // Once is enough to know that it will be in the way the next time.
                if let Some(journal) = self.request.journal
                    && (patience::is_silent(error) || win32::is_damaged(error))
                    && path.starts_with(&job.folder.source_path)
                {
                    journal.troubled(&job.relative());
                }
                false
            }
            _ => false,
        };
        if let Some(unwanted) = self.request.unwanted
            && matches!(report.outcome, Outcome::Published { .. } | Outcome::Confirmed { .. })
        {
            unwanted.ledger().arrived(&job.relative());
        }
        self.file(report);
        // If its drive went away, it is still to be copied.
        if !arrives && !self.lost.load(Ordering::Relaxed) {
            self.request.progress.left(job.size);
        }
    }

    /// The person took it out of the copy before it arrived.
    fn dropped(&self, relative: &Path, size: u64) {
        self.request.progress.not_found(size);
        if let Some(unwanted) = self.request.unwanted {
            unwanted.ledger().not_found(relative, size);
            unwanted.pass(relative);
        }
    }

    pub fn skipped(&self, size: u64) {
        self.request.progress.left(size);
        self.lock().skipped += 1;
    }

    fn file(&self, report: Report) {
        match report.outcome {
            Outcome::Published { bytes, compared, stripped } => {
                let mut summary = self.lock();
                summary.published += 1;
                summary.compared += u64::from(compared);
                summary.stripped += u64::from(stripped);
                summary.bytes += bytes;
            }
            Outcome::Confirmed { bytes, stripped } => {
                self.request.progress.confirmed(bytes);
                let mut summary = self.lock();
                summary.confirmed += 1;
                summary.stripped += u64::from(stripped);
            }
            Outcome::Conflict { path } => self.conflict(&path, Trouble::Exists),
            Outcome::Cancelled => self.lock().cancelled = true,
            Outcome::Rejected { path, reason } => self.unsuitable(&path, reason),
            Outcome::Failed { stage, path, error } => self.failed(&path, stage, error),
        }
        if let Some(left) = report.leftover {
            self.leftover(left);
        }
    }

    pub fn failed(&self, path: &Path, stage: Stage, error: io::Error) {
        if patience::is_stopped(&error) {
            return self.cancel();
        }
        if let Some(side) = patience::dead(&error) {
            // What was not copied because of that is not anybody's fault.
            self.lock().silent = Some(side);
            self.lost.store(true, Ordering::Relaxed);
            return;
        }
        // What was open fails a moment before Windows admits that the drive is gone.
        for _ in 0..20 {
            if self.is_lost() {
                return;
            }
            if !win32::is_cut(&error) {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.lock().worth_retrying = true;
        self.error(path, Trouble::Failed { stage, error });
    }

    pub fn unsuitable(&self, path: &Path, reason: Rejection) {
        // Without its drive, a file looks just like one that somebody deleted.
        if self.is_lost() {
            return;
        }
        let trouble = Trouble::Unsuitable(reason);
        match reason {
            Rejection::DestinationIsFolder
            | Rejection::DestinationIsFile
            | Rejection::DestinationIsLink => self.conflict(path, trouble),
            _ => {
                self.lock().links += u64::from(reason == Rejection::SourceIsLink);
                self.error(path, trouble);
            }
        }
    }

    pub fn conflict(&self, path: &Path, trouble: Trouble) {
        self.request.progress.conflict();
        self.keep(path, trouble, |summary| &mut summary.conflicts);
    }

    fn error(&self, path: &Path, trouble: Trouble) {
        self.request.progress.error();
        self.keep(path, trouble, |summary| &mut summary.errors);
    }

    fn keep(&self, path: &Path, trouble: Trouble, count: fn(&mut Summary) -> &mut u64) {
        let relative = match trouble {
            Trouble::Leftover(_) => None,
            _ => self.relative(path),
        };
        let problem = Arc::new(Problem { path: self.shown(path), relative, trouble });
        self.request.progress.problem(&problem);
        let mut summary = self.lock();
        *count(&mut summary) += 1;
        if summary.problems.len() < MAX_PROBLEMS {
            summary.problems.push(problem);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_read_back_makes_room_to_write_but_only_so_much() {
        let turns = Turns::default();
        let taken = || *turns.lock();
        let mut read_back = Vec::new();
        for already in 0..BIG_AT_ONCE {
            let turn = turns.take();
            assert_eq!(taken(), (1, already + 1));
            turn.written();
            turn.written();
            read_back.push(turn);
        }
        assert_eq!(taken(), (0, BIG_AT_ONCE));
        thread::scope(|scope| {
            // It has to wait for one of those to end.
            let next = scope.spawn(|| drop(turns.take()));
            thread::sleep(Duration::from_millis(50));
            assert!(!next.is_finished());
            read_back.pop();
        });
        read_back.clear();
        assert_eq!(taken(), (0, 0));

        let writing: Vec<_> = (0..WRITTEN_AT_ONCE).map(|_| turns.take()).collect();
        thread::scope(|scope| {
            let next = scope.spawn(|| drop(turns.take()));
            thread::sleep(Duration::from_millis(50));
            assert!(!next.is_finished());
            writing[0].written();
        });
        drop(writing);
        assert_eq!(taken(), (0, 0));
    }
}
