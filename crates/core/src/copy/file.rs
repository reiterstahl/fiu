//! Copies one file so that its final name only ever holds the whole thing.
//!
//! 1. The source is opened so that nobody can change it, and both ends are checked before anything
//!    is created.
//! 2. The bytes go to a temporary file next to the destination.
//! 3. The temporary is opened so that nobody else can write, rename or delete it. Through that same
//!    handle it is sent to the drive, read back from there, compared with the source and given its
//!    final name, which fails if the name is taken. There is no moment in between when somebody
//!    could swap it.
//!
//! Small files take a shorter way. Fiu creates the temporary itself and never lets go of it until it
//! has its final name. It is also much faster: an antivirus looks at a file every time that somebody
//! opens it to read it, and here nobody opens it again.
//!
//! Big files take it too, if they are to be checked. Windows would keep in memory all that it can of
//! them, and a slow drive would then need minutes to write it down, with nobody knowing how far it
//! got. Written by Fiu straight to the drive, what counts as copied is already there.
//!
//! If anything goes wrong, the temporary is deleted only after confirming that it is ours.

use super::check;
use super::patience::{self, Event, ask, ask_for, at_a_glance, let_go};
use super::progress::Follow;
use super::tree::Turn;
use super::{Doing, Leftover, Outcome, Rejection, Report, Request, Side, Stage, Verify};
use crate::checkpoint::Step;
use crate::cloud;
use crate::journal::Journal;
use crate::list::Sum;
use crate::volume;
use crate::win32::{self, Identity, Next};
use blake3::{Hash, Hasher};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::hash::{BuildHasher, Hasher as _};
use std::io::{self, ErrorKind};
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::Scope;
use std::time::{Duration, Instant};
use std::{mem, panic, slice, thread};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND, GENERIC_READ, GENERIC_WRITE,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_NO_BUFFERING,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
};

/// Every temporary starts with this, so that one left behind by a power cut can be recognised.
pub const TEMPORARY_PREFIX: &str = ".fiu-";

pub(super) const BLOCK: usize = 1 << 20;
const PAGE: usize = 4096;
const WORTH_A_THREAD: u64 = 8 << 20;
/// How many blocks may be waiting between whoever reads and whoever writes.
const AHEAD: usize = 4;
/// After the network is cut, a server may keep for minutes what was open there. Waiting for a while
/// is better than starting a big file again.
const UNTIL_LET_GO: Duration = Duration::from_secs(60);
/// From this size on, a file is a job for the drive and not for the processor, and it is worth going
/// on from the middle of it.
pub(super) const BIG: u64 = 16 << 20;

/// Copies one file whose folders may still not exist.
pub fn copy_file(request: &Request) -> Report {
    match locate(request) {
        Ok((source, destination)) => copy_located(request, &source, &destination),
        Err(outcome) => Report { outcome, leftover: None },
    }
}

/// The same, once its real paths are known.
pub(super) fn copy_located(request: &Request, source: &Path, destination: &Path) -> Report {
    let mut report = copy_one(request, source, destination, Path::new(""), true, None, None);
    let compared = matches!(
        report.outcome,
        Outcome::Published { compared: true, .. } | Outcome::Confirmed { .. }
    );
    if compared
        && let Some(folder) = destination.parent()
        && let Err(error) = win32::open_folder(folder)
            .and_then(|folder| win32::flush_folder(&folder))
            .and_then(|()| volume::settle(folder))
    {
        report.outcome = Outcome::Failed { stage: Stage::Flushing, path: folder.to_owned(), error };
    }
    report
}

/// Looks at everything that can be known before creating anything, and then creates the folders that
/// are missing.
pub(super) fn locate(request: &Request) -> Result<(PathBuf, PathBuf), Outcome> {
    let source_path = final_name(request.source)?;
    let destination = final_name(request.destination)?;
    let source = Source::open(request, &source_path, false)?;

    let at_destination = failed(Stage::CheckingDestination, &destination);
    if let Some(error) = existing(request, &destination)? {
        // Asking for no access at all works even on files that are in use.
        let file = File::options().access_mode(0).open(&destination);
        if file.and_then(|file| win32::identity(&file)).is_ok_and(|it| it == source.identity) {
            return Err(rejected(&destination, Rejection::SameFile));
        }
        // It may be the one that an earlier run left there. Its content will tell.
        if request.resumed().is_none() || !matches!(error, Outcome::Conflict { .. }) {
            return Err(error);
        }
    }

    // The real folders, with no aliases, and in the form that has no length limit.
    let resolve = |path: &Path| {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        };
        Ok(volume::real_path(folder)?.join(name))
    };
    let source_path = resolve(&source_path).map_err(failed(Stage::OpeningSource, &source_path))?;
    if let Some(folder) = destination.parent() {
        fs::create_dir_all(folder).map_err(&at_destination)?;
    }
    let destination = resolve(&destination).map_err(&at_destination)?;
    Ok((source_path, destination))
}

/// What to say if something has that name. This only avoids copying for nothing: whether the name is
/// free is decided when publishing.
fn existing(request: &Request, destination: &Path) -> Result<Option<Outcome>, Outcome> {
    match metadata(request, Side::Destination, destination) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(Stage::CheckingDestination, destination)(e)),
        Ok(found) if found.is_dir() => {
            Ok(Some(rejected(destination, Rejection::DestinationIsFolder)))
        }
        Ok(_) => Ok(Some(Outcome::Conflict { path: destination.to_owned() })),
    }
}

/// What a name is, without following links.
pub(super) fn metadata(request: &Request, side: Side, path: &Path) -> io::Result<Metadata> {
    let path = path.to_owned();
    ask(request, side, move || fs::symlink_metadata(path))
}

/// Copies one file between folders that exist, given by their real paths. `relative` is the part of
/// the path that both sides have in common.
pub(super) fn copy_one(
    request: &Request,
    source_path: &Path,
    destination: &Path,
    relative: &Path,
    may_exist: bool,
    over: Option<&Seen>,
    turn: Option<&Turn>,
) -> Report {
    request.progress.started(source_path);
    if may_exist
        && over.is_none()
        && let Some(journal) = request.resumed()
        && let Some(outcome) = confirm(request, journal, source_path, destination, relative)
    {
        if !matches!(outcome, Outcome::Confirmed { .. } | Outcome::Cancelled) {
            count_again(request, relative);
        }
        return Report { outcome, leftover: None };
    }
    if over.is_none() {
        count_again(request, relative);
    }
    let mut plan = match plan(request, source_path, destination, relative, may_exist, over, turn) {
        Ok(plan) => plan,
        Err(outcome) => return Report { outcome, leftover: None },
    };
    let size = plan.source.file_size();
    let follow =
        Mutex::new(request.progress.follow(source_path, request.current, size, Doing::Copying));
    let mut temporary = Temporary::of(&plan, request);
    let result = transfer(request, &mut plan, &mut temporary, &follow);
    let mut follow = lock(&follow);
    let report = match result {
        Ok(outcome) => {
            follow.publish();
            Report { outcome, leftover: temporary.abandoned.take() }
        }
        Err(outcome) if temporary.is_known && is_for_later(request, &plan, &outcome) => {
            // If this fails, the next run will notice when it compares it.
            let _ = ask_for(request, Side::Destination, size, move || {
                temporary.keep();
                Ok(())
            });
            follow.postpone();
            Report { outcome, leftover: None }
        }
        Err(outcome) => Report { outcome, leftover: discard(request, temporary) },
    };
    let_go(request, plan.source);
    report
}

/// Deletes a temporary if it is there and it is ours. Tells about it only if it had to stay.
fn discard(request: &Request, temporary: Temporary) -> Option<Leftover> {
    temporary.identity?;
    // If its disk does not answer there is nothing to add to that.
    ask(request, Side::Destination, move || Ok(temporary.discard())).ok().flatten()
}

/// Before anything is created at the destination, so that there is nothing to clean if it fails.
fn download(request: &Request, path: &Path, size: u64) -> Result<(), Outcome> {
    let _follow = request.progress.follow(path, request.current, size, Doing::Downloading);
    let arrived = |bytes| {
        if let Some(away) = request.away {
            away.arrived(bytes);
        }
    };
    let is_here = cloud::bring(path, &|| !request.cancelled(), &arrived);
    if is_here.map_err(failed(Stage::Downloading, path))? {
        Ok(())
    } else {
        Err(Outcome::Cancelled)
    }
}

/// What an earlier run left there is not there anymore.
fn count_again(request: &Request, relative: &Path) {
    if let Some(bytes) = request.resumed().and_then(|journal| journal.published(relative)) {
        request.progress.again(1, bytes);
    }
}

/// Whether there is a point in keeping what is halfway: nothing is wrong with it.
fn is_for_later(request: &Request, plan: &Plan, outcome: &Outcome) -> bool {
    let is_gone = |path| !is_present(request, volume::root(path));
    match outcome {
        Outcome::Cancelled => request.control.is_postponed(),
        Outcome::Failed { error, .. } => {
            win32::is_busy(error)
                || patience::dead(error).is_some()
                || is_gone(plan.source_path)
                || is_gone(plan.destination)
        }
        _ => false,
    }
}

/// Whether a drive is there. One that takes long to say so is there.
pub(super) fn is_present(request: &Request, root: &Path) -> bool {
    let root = root.to_owned();
    at_a_glance(request, move || volume::is_present(&root)).unwrap_or(true)
}

/// Whether an earlier run of this same copy left this file done. `None` if there is nothing there.
fn confirm(
    request: &Request,
    journal: &Journal,
    source_path: &Path,
    destination: &Path,
    relative: &Path,
) -> Option<Outcome> {
    let there = match metadata(request, Side::Destination, destination) {
        Ok(there) => there,
        Err(error) if patience::is_left(&error) => {
            return Some(failed(Stage::CheckingDestination, destination)(error));
        }
        Err(_) => return None,
    };
    if there.is_dir() || there.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return None;
    }
    // Looking does not ask to read, so it does not matter if somebody is using the file.
    if let Ok(source) = Glimpse::of(request, Side::Source, source_path)
        && journal.is_done(relative, &source.metadata, &there)
    {
        let bytes = there.len();
        let add = || {
            if let Some(sums) = request.sums {
                sums.add(relative, destination, journal.sum_of(relative));
            }
        };
        if source.streams.is_empty() {
            add();
            return Some(Outcome::Confirmed { bytes, stripped: false });
        }
        // The journal only answers for the main content. The rest is small, and it is read again.
        let vouched = Glimpse::of(request, Side::Destination, destination)
            .map_err(failed(Stage::Comparing, destination))
            .and_then(|copy| {
                let streams = &source.streams;
                has_streams(request, source_path, destination, &copy.file, streams)
            });
        return Some(match vouched {
            Ok(Some(stripped)) => {
                add();
                Outcome::Confirmed { bytes, stripped }
            }
            Ok(None) => Outcome::Conflict { path: destination.to_owned() },
            Err(outcome) => outcome,
        });
    }
    // It was published just before the end, or it is not ours, or something changed since then. The
    // content decides, and in any case nothing is touched.
    let result = Source::open(request, source_path, false).and_then(|source| {
        let comparing = failed(Stage::Comparing, destination);
        let path = destination.to_owned();
        let opened = ask(request, Side::Destination, move || {
            let copy = File::options()
                .access_mode(GENERIC_READ)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_NO_BUFFERING)
                .open(path)?;
            Ok((win32::identity(&copy)?, copy.metadata()?, Arc::new(copy)))
        });
        let (identity, found, copy) = opened.map_err(&comparing)?;
        if identity == source.identity {
            return Err(rejected(destination, Rejection::SameFile));
        }
        let conflict = || Outcome::Conflict { path: destination.to_owned() };
        if found.len() != source.file_size()
            || found.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Ok(conflict());
        }
        let same = check::same(request, &source.file, &copy, found.len(), &|_| ());
        let same = same.map_err(&comparing)?;
        go_on(request)?;
        if !same {
            return Ok(conflict());
        }
        let file = Arc::clone(&source.file);
        let streams = ask(request, Side::Source, move || win32::streams(&file))
            .map_err(failed(Stage::Comparing, source_path))?;
        let Some(stripped) = has_streams(request, source_path, destination, &copy, &streams)?
        else {
            return Ok(conflict());
        };
        journal.file(relative, &source.metadata, &found, true);
        if let Some(sums) = request.sums {
            sums.add(relative, destination, None);
        }
        Ok(Outcome::Confirmed { bytes: found.len(), stripped })
    });
    Some(result.unwrap_or_else(|outcome| outcome))
}

/// Whether the copy has the same streams besides the main one. `None` if it does not. If its drive
/// cannot keep them, whether something was lost with that.
fn has_streams(
    request: &Request,
    source_path: &Path,
    destination: &Path,
    copy: &File,
    streams: &[(OsString, u64)],
) -> Result<Option<bool>, Outcome> {
    if streams.is_empty() {
        return Ok(Some(false));
    }
    if !win32::keeps_streams(copy) {
        return Ok(Some(win32::are_more(streams)));
    }
    let same = check::streams(request, source_path, destination, streams)
        .map_err(failed(Stage::Comparing, destination))?;
    go_on(request)?;
    Ok(same.then_some(false))
}

/// What can be known of a file without asking to read it.
struct Glimpse {
    file: File,
    metadata: Metadata,
    streams: Vec<(OsString, u64)>,
}

impl Glimpse {
    fn of(request: &Request, side: Side, path: &Path) -> io::Result<Self> {
        let path = path.to_owned();
        ask(request, side, move || {
            let file = File::options()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            Ok(Self { metadata: file.metadata()?, streams: win32::streams(&file)?, file })
        })
    }
}

/// Deletes the temporaries that earlier runs of this copy could not. Nobody else uses that prefix,
/// and nobody else is running this copy: its journal is ours. `relative` is the same folder from the
/// root of the copy, or `None` if a file is copied on its own.
pub(super) fn sweep(
    request: &Request,
    folder: &Path,
    relative: Option<&Path>,
    journal: &Journal,
) -> Vec<Leftover> {
    let prefix = journal.prefix();
    let ours = move |path: &Path| {
        path.file_name().is_some_and(|name| {
            name.as_encoded_bytes().starts_with(prefix.as_bytes())
                && name.as_encoded_bytes().ends_with(b".tmp")
        })
    };
    let path = folder.to_owned();
    let found = ask(request, Side::Destination, move || {
        let entries = path.read_dir()?.filter_map(|entry| Some(entry.ok()?.path()));
        Ok(entries.filter(|path| ours(path)).collect::<Vec<_>>())
    });
    let found = match found {
        Ok(found) => found,
        Err(error) => return vec![Leftover { path: folder.to_owned(), error }],
    };
    let mut left = Vec::new();
    for path in found {
        // The ones that are halfway wait for their file.
        if path.file_name().is_some_and(|name| journal.may_need(relative, name)) {
            continue;
        }
        let its = path.clone();
        let deleted = ask(request, Side::Destination, move || delete(&its));
        left.extend(deleted.err().map(|error| Leftover { path, error }));
    }
    left
}

/// Tries again for a while if somebody is using the file, such as an antivirus or an indexer looking
/// at one that has just appeared.
pub(super) fn patiently(open: impl FnMut() -> io::Result<File>) -> io::Result<File> {
    patiently_for(Duration::from_secs(2), &|| true, open)
}

fn patiently_for<T>(
    limit: Duration,
    go_on: &dyn Fn() -> bool,
    mut open: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let begun = Instant::now();
    loop {
        match open() {
            Err(e) if win32::is_busy(&e) && begun.elapsed() < limit && go_on() => {
                thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

fn delete(path: &Path) -> io::Result<()> {
    // After a cut, a server takes a moment to let go of what we had open there.
    let file = patiently(|| {
        File::options()
            .access_mode(DELETE | FILE_WRITE_ATTRIBUTES)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    })?;
    win32::delete(&file)
}

/// Deletes the temporaries that were being kept and that nobody is going to need, because the copy
/// is over. `destination` is where the whole copy goes.
pub(crate) fn clean(journal: &Journal, destination: &Path) -> Vec<Leftover> {
    let mut left = Vec::new();
    for (relative, number) in journal.unclaimed() {
        let folder = match relative.parent() {
            Some(inside) => destination.join(inside),
            None => destination.with_file_name(""),
        };
        let path = folder.join(journal.temporary(number));
        // Its folder may already have the date of the original.
        let before = win32::open_folder(&folder).and_then(|it| Ok((it.metadata()?, it)));
        match delete(&path) {
            Ok(()) => {
                if let Ok((before, folder)) = before {
                    let _ = win32::dress(&folder, None, Some(before.last_write_time()), None);
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(error) => left.push(Leftover { path, error }),
        }
    }
    left
}

fn plan<'a>(
    request: &Request,
    source_path: &'a Path,
    destination: &'a Path,
    relative: &'a Path,
    may_exist: bool,
    over: Option<&'a Seen>,
    turn: Option<&'a Turn<'a>>,
) -> Result<Plan<'a>, Outcome> {
    if may_exist
        && over.is_none()
        && let Some(outcome) = existing(request, destination)?
    {
        return Err(outcome);
    }
    Ok(Plan {
        source: Source::open(request, source_path, true)?,
        source_path,
        destination,
        relative,
        over,
        turn,
        sum: None,
    })
}

struct Plan<'a> {
    source: Source,
    source_path: &'a Path,
    destination: &'a Path,
    relative: &'a Path,
    /// What somebody agreed to replace.
    over: Option<&'a Seen>,
    /// If it is one of the big ones of a folder.
    turn: Option<&'a Turn<'a>>,
    /// The SHA-256 of what was read, if it is for a list and once there is one.
    sum: Option<Sum>,
}

/// A file as it was when somebody looked at it.
pub(super) struct Seen {
    identity: Identity,
    pub metadata: Metadata,
}

impl Seen {
    /// `None` if there is nothing with that name.
    pub fn at(request: &Request, side: Side, path: &Path) -> Result<Option<Self>, Outcome> {
        let own = path.to_owned();
        let looked = ask(request, side, move || {
            let file = File::options()
                .access_mode(FILE_READ_ATTRIBUTES)
                // The second one is only for folders.
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
                .open(own)?;
            Ok(Self { identity: win32::identity(&file)?, metadata: file.metadata()? })
        });
        match looked {
            Ok(seen) => Ok(Some(seen)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failed(Stage::CheckingDestination, path)(e)),
        }
    }

    /// `path` is where it was seen, at the destination.
    pub fn is_as_it_was(&self, request: &Request, path: &Path) -> bool {
        matches!(Self::at(request, Side::Destination, path), Ok(Some(now))
            if now.identity == self.identity
                && now.metadata.len() == self.metadata.len()
                && now.metadata.last_write_time() == self.metadata.last_write_time())
    }

    pub fn is(&self, identity: Identity) -> bool {
        self.identity == identity
    }

    pub fn is_link(&self) -> bool {
        self.metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
}

/// What is arriving, and whether it is the very same file that is already there.
pub(super) fn look(
    request: &Request,
    path: &Path,
    there: &Seen,
) -> Result<(Metadata, bool), Outcome> {
    // Without asking to read it: it may be in the cloud, and nobody has decided yet.
    let source = Seen::at(request, Side::Source, path)?
        .ok_or_else(|| rejected(path, Rejection::SourceMissing))?;
    if source.is_link() {
        return Err(rejected(path, Rejection::SourceIsLink));
    }
    Ok((source.metadata, source.identity == there.identity))
}

/// A file that cannot change while this exists.
struct Source {
    file: Arc<File>,
    identity: Identity,
    metadata: Metadata,
    has: Has,
    /// All of it, if it is small and it is only its content.
    content: Option<io::Result<Pages>>,
}

/// What a file has besides its content, its dates and its simple attributes.
enum Has {
    Nothing,
    /// Only other streams, with these names and sizes.
    Streams(Vec<(OsString, u64)>),
    /// Something that only Windows knows how to copy, and maybe streams too.
    More(Vec<(OsString, u64)>),
}

impl Source {
    fn file_size(&self) -> u64 {
        self.metadata.len()
    }

    /// Whether Fiu can go on with it from the middle.
    fn is_almost_plain(&self) -> bool {
        !matches!(self.has, Has::More(_))
    }

    /// Its other streams, such as the note that says that it came from the internet.
    fn streams(&self) -> &[(OsString, u64)] {
        match &self.has {
            Has::Nothing => &[],
            Has::Streams(streams) | Has::More(streams) => streams,
        }
    }

    /// With `reads`, a small file is read at once: asking the disk many times takes longer.
    fn open(request: &Request, path: &Path, reads: bool) -> Result<Self, Outcome> {
        // Opening it to read is already asking for it.
        if request.progress.has_away()
            && let Ok(found) = metadata(request, Side::Source, path)
            && cloud::is_away(&found)
        {
            download(request, path, found.len())?;
        }
        let own = path.to_owned();
        ask(request, Side::Source, move || Self::open_now(&own, reads))
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound => rejected(path, Rejection::SourceMissing),
                _ => failed(Stage::OpeningSource, path)(e),
            })?
            .ok_or_else(|| rejected(path, Rejection::SourceIsLink))
    }

    /// `None` if it is a link.
    fn open_now(path: &Path, reads: bool) -> io::Result<Option<Self>> {
        let file = File::options()
            .access_mode(GENERIC_READ)
            // Others may read it. Nobody can write, rename or delete it until we finish.
            .share_mode(FILE_SHARE_READ)
            // Opens a link itself, not what it points to.
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(None);
        }
        let identity = win32::identity(&file)?;
        let (mut has, mut content) = (Has::Nothing, None);
        if reads {
            if win32::is_plain(&file, &metadata) {
                let size = metadata.len() as usize;
                content = (size <= BLOCK).then(|| {
                    let mut pages = Pages::new(size);
                    read_whole(&file, pages.bytes(), size).map(|()| pages)
                });
            } else {
                let streams = win32::streams(&file)?;
                has = if win32::is_almost_plain(&file, &metadata) {
                    Has::Streams(streams)
                } else {
                    Has::More(streams)
                };
            }
        }
        Ok(Some(Self { file: Arc::new(file), identity, metadata, has, content }))
    }
}

/// The path as Windows will understand it, if it can name a file.
pub(crate) fn final_name(path: &Path) -> Result<PathBuf, Outcome> {
    let bad = || rejected(path, Rejection::BadName);
    let text = path.as_os_str().as_encoded_bytes();
    if text.ends_with(b"\\") || text.ends_with(b"/") {
        return Err(bad());
    }
    let full = std::path::absolute(path).map_err(|_| bad())?;
    match full.file_name() {
        // A colon names a stream inside another file, which would slip past every check.
        Some(name) if !name.as_encoded_bytes().contains(&b':') => Ok(full),
        _ => Err(bad()),
    }
}

/// Everything between a checked plan and a file with its final name.
fn transfer(
    request: &Request,
    plan: &mut Plan,
    temporary: &mut Temporary,
    follow: &Mutex<Follow>,
) -> Result<Outcome, Outcome> {
    let total = plan.source.metadata.len();
    let verify = request.verify == Verify::Blake3;
    let dressed = |plan: &Plan, temporary: &mut Temporary, stripped| {
        let source = &plan.source.metadata;
        let attributes = Some(win32::plain_attributes(source));
        publish(request, plan, temporary, Some(source.last_write_time()), attributes, stripped)
    };
    let mut sum = request.sums.map(|_| Sha256::new());
    let ended = |sum: Option<Sha256>| sum.map(|sum| sum.finalize().into());
    if let Some(place) = take_up(request, plan, temporary, follow, &mut sum)? {
        go_from(request, plan, temporary, follow, place, &mut sum)?;
        plan.sum = ended(sum);
        let stripped = is_stripped(request, plan, temporary)?;
        return dressed(plan, temporary, stripped);
    }
    if let Some(content) = plan.source.content.take() {
        let content = content.map_err(failed(Stage::Copying, plan.source_path))?;
        transfer_small(request, plan, temporary, follow, content, &mut sum)?;
        plan.sum = ended(sum);
        return dressed(plan, temporary, false);
    }
    if verify && is_for_fiu(plan) {
        create(request, plan, temporary, FILE_FLAG_NO_BUFFERING)?;
        // From here on it is worth keeping, however this ends.
        if let Some(journal) = request.journal {
            journal.began(plan.relative, temporary.number);
            temporary.is_known = true;
        }
        step(request, Step::TemporaryCreated, Stage::Copying, plan)?;
        go_from(request, plan, temporary, follow, 0, &mut sum)?;
        plan.sum = ended(sum);
        let stripped = is_stripped(request, plan, temporary)?;
        return dressed(plan, temporary, stripped);
    }
    let original = if verify {
        let original = fill_and_hash(request, plan, temporary, follow, &mut sum)?;
        plan.sum = ended(sum);
        Some(original)
    } else {
        fill(request, plan, temporary, &|done| lock(follow).copied(done))?;
        None
    };
    step(request, Step::Copied, Stage::Copying, plan)?;

    let read_only = plan.source.metadata.permissions().readonly();
    let comparing = failed(Stage::Comparing, plan.destination);
    if verify {
        lock(follow).now(Doing::Settling);
    }
    // To read it from the drive, Windows has to write down first all that it still had in memory.
    let held = lend(request, temporary, total, move |temporary| {
        Ok(temporary.hold(verify, read_only).map(|()| temporary.size()))
    });
    let size = held.map_err(&comparing)??.map_err(&comparing)?;
    if size != total {
        return Err(comparing(differs(format!("the copy has {size} bytes instead of {total}"))));
    }
    if let Some(original) = original {
        compare(request, plan, temporary, follow, 0, original)?;
        compare_streams(request, plan, temporary)?;
    }
    step(request, Step::Verified, Stage::Comparing, plan)?;

    // `CopyFile2` keeps the date and the attributes. The one about reading was only taken away to be
    // able to send the file to the drive.
    let attributes = read_only.then(|| win32::plain_attributes(&plan.source.metadata));
    let stripped = is_stripped(request, plan, temporary)?;
    publish(request, plan, temporary, None, attributes, stripped)
}

/// Whether it is better to copy it without Windows.
fn is_for_fiu(plan: &Plan) -> bool {
    let root = volume::root(plan.source_path);
    // Inside one shared folder, the server can copy it without sending it here and back.
    let is_up_to_the_server = volume::is_shared(root) && root == volume::root(plan.destination);
    plan.source.file_size() >= BIG && plan.source.is_almost_plain() && !is_up_to_the_server
}

/// Creates the temporary, which nobody else can write, rename or delete from the first moment.
fn create(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    flags: u32,
) -> Result<(), Outcome> {
    loop {
        match lend(request, temporary, 0, move |temporary| temporary.create(flags)) {
            // Somebody has a file with that name. It is not ours: try another name.
            Err(e) if is_taken(&e) => {
                *temporary = Temporary::beside(plan.destination, request.journal);
            }
            result => return result.map_err(failed(Stage::Copying, plan.destination)),
        }
    }
}

/// Whether the source has other streams that the copy could not keep. Windows leaves them behind
/// without a word.
fn is_stripped(request: &Request, plan: &Plan, temporary: &mut Temporary) -> Result<bool, Outcome> {
    Ok(win32::are_more(plan.source.streams())
        && !keeps_streams(request, temporary).map_err(failed(Stage::Copying, plan.destination))?)
}

/// Whether the drive of the destination can keep more than one stream in each file.
fn keeps_streams(request: &Request, temporary: &mut Temporary) -> io::Result<bool> {
    lend(request, temporary, 0, |temporary| Ok(win32::keeps_streams(temporary.opened()?)))
}

/// Sends the copy to the drive and reads it back from there, from one point to the end.
fn compare(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    follow: &Mutex<Follow>,
    start: u64,
    original: Hash,
) -> Result<(), Outcome> {
    let comparing = failed(Stage::Comparing, plan.destination);
    let size = plan.source.file_size();
    lock(follow).now(Doing::Settling);
    lend(request, temporary, size, |temporary| temporary.opened()?.sync_all())
        .map_err(failed(Stage::Flushing, plan.destination))?;
    if let Some(turn) = plan.turn {
        turn.written();
    }
    go_on(request)?;
    lock(follow).now(Doing::Checking);
    let ready = |_| go_on(request).is_ok();
    let mut read = |mut pages: Pages, place| {
        let (pages, bytes) = lend(request, temporary, 0, move |temporary| {
            let bytes = read_block(temporary.opened()?, pages.bytes(), place, size)?;
            Ok((pages, bytes))
        })?;
        lock(follow).compared(bytes as u64);
        Ok((pages, bytes))
    };
    let copied = hash(start, size, &ready, &mut read, &mut None);
    if copied.map_err(&comparing)?.ok_or(Outcome::Cancelled)? != original {
        return Err(comparing(differs("the copy is not the same as the source".into())));
    }
    Ok(())
}

/// Opens what an earlier run left of this file, and says up to where it is the same as the source.
///
/// Nobody's word is taken for it: not the journal's, nor the size of the file, which after an abrupt
/// end may count bytes that never got to the drive. Everything is read back and compared.
fn take_up(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    follow: &Mutex<Follow>,
    sum: &mut Option<Sha256>,
) -> Result<Option<u64>, Outcome> {
    if !temporary.is_known {
        return Ok(None);
    }
    let (total, copying) = (plan.source.file_size(), failed(Stage::Copying, plan.destination));
    lock(follow).now(Doing::Recovering);
    let is_there = patiently_for(UNTIL_LET_GO, &|| go_on(request).is_ok(), || {
        lend(request, temporary, 0, Temporary::reopen)
    });
    go_on(request)?;
    let mut anew = || {
        lock(follow).now(Doing::Copying);
        let new = Temporary::beside(plan.destination, request.journal);
        mem::replace(temporary, new)
    };
    match is_there {
        // Now it needs Windows to copy it, and Windows only knows how to do it whole.
        Ok(true) if !plan.source.is_almost_plain() => {
            return match discard(request, anew()) {
                None => Ok(None),
                Some(left) => Err(failed(Stage::Copying, &left.path)(left.error)),
            };
        }
        Ok(true) => {}
        Ok(false) => {
            anew();
            return Ok(None);
        }
        Err(error) if win32::is_busy(&error) => {
            // It is copied from the beginning, and what had to stay is told about.
            let path = anew().path;
            temporary.abandoned = Some(Leftover { path, error });
            return Ok(None);
        }
        Err(error) => return Err(copying(error)),
    }
    let there = lend(request, temporary, 0, |temporary| temporary.size()).map_err(&copying)?;
    // The last block may be shorter, but only if it is also the last one of the source.
    let end = if there < total { there - there % BLOCK as u64 } else { total };
    let (mut same, mut room) = (0, Some(Pages::new(BLOCK)));
    let at_source = failed(Stage::Copying, plan.source_path);
    read_ahead(request, &plan.source.file, 0, end, at_source, |place, block, bytes| {
        go_on(request)?;
        let mut pages = room.take().unwrap_or_else(|| Pages::new(BLOCK));
        let there = lend(request, temporary, 0, move |temporary| {
            let read = temporary.opened()?.seek_read(pages.bytes(), place)?;
            Ok((pages, read))
        });
        let is_same = match there {
            Ok((mut pages, read)) => {
                let is_same = read >= bytes && pages.bytes()[..bytes] == block.bytes()[..bytes];
                room = Some(pages);
                is_same
            }
            Err(error) if patience::is_left(&error) => return Err(copying(error)),
            // If it cannot be read, it is written again.
            Err(_) => false,
        };
        if is_same {
            same = place + bytes as u64;
            if let Some(sum) = sum {
                sum.update(&block.bytes()[..bytes]);
            }
            lock(follow).kept(bytes as u64);
        }
        Ok(is_same)
    })?;
    Ok(Some(same))
}

/// Copies from one point to the end, and checks that part. What is before is already known to be
/// fine, and `sum` has it already.
fn go_from(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    follow: &Mutex<Follow>,
    start: u64,
    sum: &mut Option<Sha256>,
) -> Result<(), Outcome> {
    let (total, copying) = (plan.source.file_size(), failed(Stage::Copying, plan.destination));
    let verify = request.verify == Verify::Blake3;
    lock(follow).now(Doing::Copying);
    let cut = move |temporary: &mut Temporary| temporary.opened()?.set_len(total);
    temporary.written = Some(start);
    // If it does not fit, it is better to know now.
    lend(request, temporary, total, cut).map_err(|e| {
        if is_too_big(plan, &e) {
            return rejected(plan.destination, Rejection::TooBigForDrive);
        }
        copying(e)
    })?;
    let mut original = Hasher::new();
    let at_source = failed(Stage::Copying, plan.source_path);
    thread::scope(|scope| {
        let adder = sum.as_mut().map(|sum| Adder::new(scope, sum));
        read_ahead(request, &plan.source.file, start, total, at_source, |place, block, bytes| {
            go_on(request)?;
            if verify {
                original.update(&block.bytes()[..bytes]);
            }
            // Straight to the drive it can only be written in whole pages.
            let whole = bytes.next_multiple_of(PAGE);
            block.bytes()[bytes..whole].fill(0);
            let own = Arc::new(mem::replace(block, Pages::new(0)));
            if let Some(adder) = &adder {
                adder.add(&own, bytes);
            }
            let written = lend(request, temporary, 0, move |temporary| {
                write_whole(temporary.opened()?, &own.all()[..whole], place)?;
                temporary.written = Some(place + whole as u64);
                Ok(own)
            })
            .map_err(&copying)?;
            if let Some(adder) = &adder {
                adder.wait();
            }
            // Nobody else has it by now.
            *block = Arc::into_inner(written).unwrap_or_else(|| Pages::new(BLOCK));
            lock(follow).copied(place + bytes as u64 - start);
            Ok(true)
        })
    })?;
    lend(request, temporary, total, cut).map_err(&copying)?;
    temporary.written = None;
    if keeps_streams(request, temporary).map_err(&copying)? {
        copy_streams(request, plan, &temporary.path)?;
    }
    step(request, Step::Copied, Stage::Copying, plan)?;
    if verify {
        compare(request, plan, temporary, follow, start, original.finalize())?;
        compare_streams(request, plan, temporary)?;
    }
    step(request, Step::Verified, Stage::Comparing, plan)
}

/// Adds each block to a sum while it is being written. This sum can take longer than writing.
struct Adder {
    blocks: SyncSender<(Arc<Pages>, usize)>,
    added: Receiver<()>,
}

impl Adder {
    fn new<'scope>(scope: &'scope Scope<'scope, '_>, sum: &'scope mut Sha256) -> Self {
        let (blocks, arriving) = sync_channel::<(Arc<Pages>, usize)>(1);
        let (say, added) = channel();
        scope.spawn(move || {
            for (pages, bytes) in arriving {
                sum.update(&pages.all()[..bytes]);
                drop(pages);
                let _ = say.send(());
            }
        });
        Self { blocks, added }
    }

    /// If the other thread died, its panic is on its way.
    fn add(&self, pages: &Arc<Pages>, bytes: usize) {
        let _ = self.blocks.send((Arc::clone(pages), bytes));
    }

    fn wait(&self) {
        let _ = self.added.recv();
    }
}

/// Read back the named streams too, where supported.
fn compare_streams(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
) -> Result<(), Outcome> {
    let comparing = failed(Stage::Comparing, plan.destination);
    let streams = plan.source.streams();
    if streams.is_empty() || !keeps_streams(request, temporary).map_err(&comparing)? {
        return Ok(());
    }
    let same = check::streams(request, plan.source_path, &temporary.path, streams);
    let same = same.map_err(&comparing)?;
    go_on(request)?;
    if !same {
        return Err(comparing(differs("the additional data differs from the source".into())));
    }
    Ok(())
}

/// What a file has besides its content, such as the note that says that it came from the internet.
fn copy_streams(request: &Request, plan: &Plan, copy: &Path) -> Result<(), Outcome> {
    let at_source = failed(Stage::Copying, plan.source_path);
    let copying = failed(Stage::Copying, plan.destination);
    for (name, size) in plan.source.streams() {
        let [from, to] = check::both(plan.source_path, copy, name);
        let from = ask(request, Side::Source, move || File::open(from)).map_err(&at_source)?;
        let to = ask(request, Side::Destination, move || File::create(to)).map_err(&copying)?;
        let (from, to) = (Arc::new(from), Arc::new(to));
        let mut read = blocks(request, Side::Source, &from, *size);
        let (mut place, mut pages) = (0, Pages::new(BLOCK));
        while place < *size {
            go_on(request)?;
            let (mut full, bytes) = read(pages, place).map_err(&at_source)?;
            let to = Arc::clone(&to);
            pages = ask(request, Side::Destination, move || {
                write_whole(&to, &full.bytes()[..bytes], place)?;
                Ok(full)
            })
            .map_err(&copying)?;
            place += bytes as u64;
        }
        ask_for(request, Side::Destination, *size, move || to.sync_all()).map_err(&copying)?;
    }
    Ok(())
}

/// A file that fits in memory at once, and that is only its content.
fn transfer_small(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    follow: &Mutex<Follow>,
    mut content: Pages,
    sum: &mut Option<Sha256>,
) -> Result<(), Outcome> {
    let total = plan.source.metadata.len() as usize;
    if let Some(sum) = sum {
        sum.update(&content.all()[..total]);
    }
    let verify = request.verify == Verify::Blake3;
    let copying = failed(Stage::Copying, plan.destination);
    create(request, plan, temporary, if verify { FILE_FLAG_NO_BUFFERING } else { 0 })?;
    step(request, Step::TemporaryCreated, Stage::Copying, plan)?;
    let mut content = lend(request, temporary, 0, move |temporary| {
        let copy = temporary.opened()?;
        // Straight to the drive it can only be written in whole pages. What is left over is cut
        // after.
        let written = if verify { content.bytes().len() } else { total };
        write_whole(copy, &content.bytes()[..written], 0)?;
        if written != total {
            copy.set_len(total as u64)?;
        }
        Ok(content)
    })
    .map_err(&copying)?;
    lock(follow).copied(total as u64);
    step(request, Step::Copied, Stage::Copying, plan)?;
    if verify {
        let same = lend(request, temporary, 0, move |temporary| {
            let copy = temporary.opened()?;
            if let Err(error) = copy.sync_all() {
                return Ok(Err(error));
            }
            let mut there = Pages::new(total);
            read_whole(copy, there.bytes(), total)?;
            Ok(Ok(there.bytes()[..total] == content.bytes()[..total]))
        });
        let comparing = failed(Stage::Comparing, plan.destination);
        let same = same.map_err(&comparing)?;
        if !same.map_err(failed(Stage::Flushing, plan.destination))? {
            return Err(comparing(differs("the copy is not the same as the source".into())));
        }
        lock(follow).compared(total as u64);
    }
    step(request, Step::Verified, Stage::Comparing, plan)
}

/// Gives the temporary its final dates, attributes and name.
fn publish(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    written: Option<u64>,
    attributes: Option<u32>,
    stripped: bool,
) -> Result<Outcome, Outcome> {
    let publishing = failed(Stage::Publishing, plan.destination);
    let conflict = || Outcome::Conflict { path: plan.destination.to_owned() };
    let created = Some(plan.source.metadata.creation_time());
    let dress = move |temporary: &mut Temporary| {
        win32::dress(temporary.opened()?, created, written, attributes)
    };
    if let Some(seen) = plan.over {
        lend(request, temporary, 0, dress).map_err(&publishing)?;
        // Somebody agreed to replace what they saw, not what may be there now.
        if !seen.is_as_it_was(request, plan.destination) {
            return Err(conflict());
        }
    }
    let (over, to) = (plan.over.is_some(), plan.destination.to_owned());
    let there = lend(request, temporary, 0, move |temporary| {
        if over {
            win32::rename_over(temporary.opened()?, &to)?;
        } else {
            dress(temporary)?;
            win32::rename_new(temporary.opened()?, &to)?;
        }
        let there = temporary.opened()?.metadata();
        // Closing it may have to wait for the disk too.
        temporary.file = None;
        Ok(there)
    })
    .map_err(|e| if is_taken(&e) { conflict() } else { publishing(e) })?;

    let (total, verify) = (plan.source.metadata.len(), request.verify == Verify::Blake3);
    // The file is already published: whatever the listener says, that is what happened.
    let _ = request.checkpoint.reached(Step::Published, plan.destination);
    // If this is lost, the next run finds the file and compares it.
    if let Some(journal) = request.journal
        && let Ok(there) = there
    {
        journal.file(plan.relative, &plan.source.metadata, &there, verify);
        if let Some(sum) = &plan.sum {
            journal.sum(plan.relative, sum);
        }
    }
    if let Some(sums) = request.sums {
        sums.add(plan.relative, plan.destination, plan.sum);
    }
    Ok(Outcome::Published { bytes: total, compared: verify, stripped })
}

/// Copies and, at the same time, hashes the source.
///
/// The hash goes right behind the copy, over bytes that Windows has just read and still has in
/// memory. That way the source is read from its drive only once.
fn fill_and_hash(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    follow: &Mutex<Follow>,
    sum: &mut Option<Sha256>,
) -> Result<Hash, Outcome> {
    let total = plan.source.metadata.len();
    let at_source = failed(Stage::Comparing, plan.source_path);
    // A thread costs more than reading a small file again from memory.
    if total < WORTH_A_THREAD {
        fill(request, plan, temporary, &|done| lock(follow).copied(done))?;
        let mut read = blocks(request, Side::Source, &plan.source.file, total);
        let hash = hash(0, total, &|_| go_on(request).is_ok(), &mut read, sum);
        return hash.map_err(at_source)?.ok_or(Outcome::Cancelled);
    }
    // How far the copy got. `None` once it failed and there is no point in going on.
    let copied = (Mutex::new(Some(0)), Condvar::new());
    let reach = |place| {
        *lock(&copied.0) = place;
        copied.1.notify_one();
    };
    thread::scope(|scope| {
        let hash = scope.spawn(|| {
            let ready = |end: u64| {
                let behind = |place: &mut Option<u64>| place.is_some_and(|place| place < end);
                let place = copied.1.wait_while(lock(&copied.0), behind);
                place.is_ok_and(|place| place.is_some()) && go_on(request).is_ok()
            };
            let mut read = blocks(request, Side::Source, &plan.source.file, total);
            hash(0, total, &ready, &mut read, sum)
        });
        // Even if the copy panics, the other thread must not wait forever.
        let abandon = OnDrop(|| reach(None));
        fill(request, plan, temporary, &|done| {
            lock(follow).copied(done);
            reach(Some(done.min(total)));
        })?;
        mem::forget(abandon);
        reach(Some(total));
        let hash = hash.join().unwrap_or_else(|payload| panic::resume_unwind(payload));
        hash.map_err(at_source)?.ok_or(Outcome::Cancelled)
    })
}

pub(super) struct OnDrop<F: Fn()>(pub F);

impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// Creates the temporary and copies everything into it.
fn fill(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    copied: &dyn Fn(u64),
) -> Result<(), Outcome> {
    loop {
        // Why we asked Windows to stop, if we did.
        let mut stopped = None;
        let so_far = Cell::new(0);
        let probe = || try_source(request, plan, so_far.get());
        let is_source_fine = || probe().is_some();
        let to = temporary.path.clone();
        let result =
            patience::copy_new(request, plan.source_path, &to, &is_source_fine, &mut |event| {
                let next = match event {
                    // If a drive went away, what is halfway is fine.
                    Event::Failed if temporary.is_known => return Next::Stop,
                    Event::Failed => return Next::GoOn,
                    Event::Opened { source, destination } => (|| {
                        let copying = failed(Stage::Copying, plan.destination);
                        temporary.identity = Some(destination.map_err(&copying)?);
                        if source.map_err(&copying)? != plan.source.identity {
                            return Err(copying(differs("the source was replaced".into())));
                        }
                        // From here on it is worth keeping, however this ends.
                        if let Some(journal) = request.journal
                            && plan.source.file_size() >= BIG
                            && plan.source.is_almost_plain()
                        {
                            let end = BLOCK as u64;
                            let head = blocks(request, Side::Source, &plan.source.file, end)(
                                Pages::new(BLOCK),
                                0,
                            );
                            let (head, _) =
                                head.map_err(failed(Stage::Copying, plan.source_path))?;
                            temporary.head = Some(head);
                            journal.began(plan.relative, temporary.number);
                            temporary.is_known = true;
                        }
                        step(request, Step::TemporaryCreated, Stage::Copying, plan)
                    })(),
                    Event::Bytes(done) => {
                        so_far.set(done);
                        copied(done);
                        go_on(request)
                    }
                };
                match next {
                    Ok(()) => Next::GoOn,
                    Err(outcome) => {
                        let keep = temporary.is_known && is_for_later(request, plan, &outcome);
                        stopped = Some(outcome);
                        if keep { Next::Stop } else { Next::Cancel }
                    }
                }
            });
        if let Some(outcome) = stopped {
            return Err(outcome);
        }
        return match result {
            Ok(()) => Ok(()),
            // Somebody has a file with that name. It is not ours: try another name.
            Err(e) if is_taken(&e) && temporary.identity.is_none() => {
                *temporary = Temporary::beside(plan.destination, request.journal);
                continue;
            }
            Err(e) if is_too_big(plan, &e) => {
                Err(rejected(plan.destination, Rejection::TooBigForDrive))
            }
            Err(e) => {
                if patience::is_left(&e) {
                    // Windows still has it, and will delete it when the disk lets it go.
                    *temporary = Temporary::beside(plan.destination, request.journal);
                }
                // Windows does not say which of the two failed.
                let is_source = patience::is_silent(&e)
                    || patience::dead(&e) == Some(Side::Source)
                    || win32::is_unreadable(&e)
                    || win32::is_damaged(&e) && !matches!(probe(), Some(Ok(())));
                let path = if is_source { plan.source_path } else { plan.destination };
                Err(failed(Stage::Copying, path)(e))
            }
        };
    }
}

/// Whether it did not fit because its drive cannot have files of that size.
fn is_too_big(plan: &Plan, error: &io::Error) -> bool {
    error.kind() == ErrorKind::StorageFull
        && volume::is_too_big(volume::root(plan.destination), plan.source.file_size())
}

/// Reads a piece of the source that was about to be copied, straight from its disk. `None` if there
/// was no answer.
fn try_source(request: &Request, plan: &Plan, place: u64) -> Option<io::Result<()>> {
    let path = plan.source_path.to_owned();
    let place = place - place % BLOCK as u64;
    at_a_glance(request, move || {
        let file = File::options()
            .access_mode(GENERIC_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_NO_BUFFERING)
            .open(path)?;
        let mut pages = Pages::new(BLOCK);
        // Windows was already a few blocks ahead of what it had told.
        for block in 0..AHEAD {
            file.seek_read(pages.bytes(), place + (block * BLOCK) as u64)?;
        }
        Ok(())
    })
}

/// Lets a helper use the temporary, and takes it back. If the disk does not answer, the helper keeps
/// it: once it can, it leaves it for another run or deletes it. `bytes` is how much may still have to
/// get to the drive.
fn lend<T: Send + 'static>(
    request: &Request,
    temporary: &mut Temporary,
    bytes: u64,
    work: impl FnOnce(&mut Temporary) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    /// It never gets lost on the way.
    struct Lent(Option<Temporary>);

    impl Drop for Lent {
        fn drop(&mut self) {
            if let Some(temporary) = self.0.take() {
                if temporary.is_known {
                    temporary.keep();
                } else {
                    temporary.discard();
                }
            }
        }
    }

    let mut lent = Lent(Some(mem::replace(temporary, Temporary::nowhere())));
    let (mut lent, result) = ask_for(request, Side::Destination, bytes, move || {
        let result = lent.0.as_mut().map(work);
        Ok((lent, result))
    })?;
    if let Some(back) = lent.0.take() {
        *temporary = back;
    }
    result.unwrap_or_else(|| Err(ErrorKind::NotFound.into()))
}

/// The standard library seeds this from the system's random numbers.
pub(crate) fn random() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// Our file next to the destination, until it is published.
struct Temporary {
    path: PathBuf,
    number: u64,
    /// The journal knows about it, so another run can go on with it.
    is_known: bool,
    /// Known since Windows created it. Without this, nothing at that path is considered ours.
    identity: Option<Identity>,
    /// Open once the copy is complete.
    file: Option<File>,
    /// Up to where there is something in it, while it is being written. It has its whole size since
    /// the beginning.
    written: Option<u64>,
    /// How the file begins. When Windows stops in the middle of a copy, it uses that place for its
    /// own notes.
    head: Option<Pages>,
    /// The one that was going to be used instead, and that somebody else has open.
    abandoned: Option<Leftover>,
}

impl Temporary {
    /// In the place of one that somebody else has.
    fn nowhere() -> Self {
        Self {
            path: PathBuf::new(),
            number: 0,
            is_known: false,
            identity: None,
            file: None,
            written: None,
            head: None,
            abandoned: None,
        }
    }

    /// With a journal, its name tells which copy it belongs to.
    fn beside(destination: &Path, journal: Option<&Journal>) -> Self {
        let number = journal.map_or_else(random, Journal::next_temporary);
        let name = match journal {
            Some(journal) => journal.temporary(number),
            None => format!("{TEMPORARY_PREFIX}{number:016x}.tmp"),
        };
        let path = destination.with_file_name(name);
        Self { path, number, ..Self::nowhere() }
    }

    /// The one that an earlier run left of this same file, or a new one.
    fn of(plan: &Plan, request: &Request) -> Self {
        let left = request
            .resumed()
            .and_then(|journal| Some((journal, journal.take_halfway(plan.relative)?)));
        match left {
            Some((journal, number)) => {
                request.progress.again(0, plan.source.file_size());
                Self {
                    path: plan.destination.with_file_name(journal.temporary(number)),
                    number,
                    is_known: true,
                    ..Self::nowhere()
                }
            }
            None => Self::beside(plan.destination, request.journal),
        }
    }

    /// Opens the one that an earlier run left, as [`Temporary::create`] does. `false` if it is gone.
    ///
    /// Nobody else uses that name: it has the number of a copy that is ours alone.
    fn reopen(&mut self) -> io::Result<bool> {
        let looked = File::options()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path);
        let looked = match looked {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            looked => looked?,
        };
        if looked.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(false);
        }
        // Windows may already have made it read-only, and then nobody could write in it.
        win32::dress(&looked, None, None, Some(0))?;
        self.identity = Some(win32::identity(&looked)?);
        let access = GENERIC_READ | GENERIC_WRITE | DELETE;
        self.file = Some(self.open(access, FILE_SHARE_READ, FILE_FLAG_NO_BUFFERING)?);
        Ok(true)
    }

    fn opened(&self) -> io::Result<&File> {
        self.file.as_ref().ok_or_else(|| ErrorKind::NotFound.into())
    }

    fn size(&self) -> io::Result<u64> {
        Ok(self.opened()?.metadata()?.len())
    }

    /// Leaves it for another run, with everything that was written already in the drive. If that
    /// fails, the next one will notice when it compares it.
    fn keep(mut self) {
        let _ = (|| {
            if let Some(file) = self.file.take() {
                // On FAT32 and exFAT, Windows would fill the rest with zeros before letting it go.
                if let Some(written) = self.written {
                    file.set_len(written)?;
                }
                return file.sync_all();
            }
            let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
            let file = self.open(FILE_WRITE_ATTRIBUTES, share, 0)?;
            win32::dress(&file, None, None, Some(0))?;
            let file = self.open(GENERIC_WRITE | FILE_READ_ATTRIBUTES, share, 0)?;
            if let Some(head) = &mut self.head
                && file.metadata()?.len() >= BLOCK as u64
            {
                write_whole(&file, head.bytes(), 0)?;
            }
            file.sync_all()
        })();
    }

    /// Opens it so that nobody else can write, rename or delete it, and makes sure it is still ours.
    ///
    /// With `from_drive`, it can be sent to the drive and what is read comes from there, not from
    /// Windows' memory.
    fn hold(&mut self, from_drive: bool, read_only: bool) -> Result<(), Outcome> {
        let (access, flags) = if from_drive {
            (GENERIC_READ | GENERIC_WRITE | DELETE, FILE_FLAG_NO_BUFFERING)
        } else {
            // Without asking to read it, no antivirus makes us wait.
            (FILE_READ_ATTRIBUTES | DELETE | FILE_WRITE_ATTRIBUTES, 0)
        };
        if from_drive && read_only {
            // Windows does not let anybody send a read-only file to the drive.
            self.open(
                FILE_WRITE_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                0,
            )
            .and_then(|file| win32::dress(&file, None, None, Some(0)))
            .map_err(failed(Stage::Flushing, &self.path))?;
        }
        let file = patiently(|| self.open(access, FILE_SHARE_READ, flags));
        self.file = Some(file.map_err(failed(Stage::Comparing, &self.path))?);
        Ok(())
    }

    /// Creates it empty, and nobody else can write, rename or delete it from the first moment.
    fn create(&mut self, flags: u32) -> io::Result<()> {
        let file = File::options()
            .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
            // The standard library only checks this one to know that creating makes sense.
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(flags)
            .open(&self.path)?;
        match win32::identity(&file) {
            Ok(identity) => self.identity = Some(identity),
            Err(error) => {
                // Nobody would know that it is ours later on.
                let _ = win32::delete(&file);
                return Err(error);
            }
        }
        self.file = Some(file);
        Ok(())
    }

    fn open(&self, access: u32, share: u32, flags: u32) -> io::Result<File> {
        let file = File::options()
            .access_mode(access)
            .share_mode(share)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | flags)
            .open(&self.path)?;
        if Some(win32::identity(&file)?) != self.identity {
            return Err(differs("the temporary file was replaced by another program".into()));
        }
        Ok(file)
    }

    /// Deletes it if it is there and it is ours. Tells about it only if it had to stay.
    fn discard(mut self) -> Option<Leftover> {
        self.identity?;
        let file = match self
            .file
            .take()
            .map_or_else(|| self.open(DELETE | FILE_WRITE_ATTRIBUTES, FILE_SHARE_READ, 0), Ok)
        {
            Ok(file) => file,
            // Windows already deleted it. If what is missing is the folder or the whole disk, the
            // code is another one, and the file may still be there when it comes back.
            Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => return None,
            // What is there now belongs to somebody else.
            Err(e) if e.kind() == ErrorKind::InvalidData => return None,
            Err(error) => return Some(Leftover { path: self.path, error }),
        };
        win32::delete(&file).err().map(|error| Leftover { path: self.path, error })
    }
}

/// Memory where a drive can write directly: that is what reading without Windows' cache asks for.
#[derive(Clone)]
#[repr(align(4096))]
struct Page(#[expect(dead_code, reason = "read through the slice in `Pages`")] [u8; PAGE]);

/// Room for so many bytes, rounded up to whole pages.
pub(super) struct Pages(Vec<Page>);

impl Pages {
    pub fn new(bytes: usize) -> Self {
        Self(vec![Page([0; PAGE]); bytes.div_ceil(PAGE)])
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: a `Page` is exactly its bytes, with no padding, and they are all initialized. The
        // slice borrows the pages, so nobody can use them in any other way.
        unsafe { slice::from_raw_parts_mut(self.0.as_mut_ptr().cast(), self.0.len() * PAGE) }
    }

    /// The same, only to look.
    fn all(&self) -> &[u8] {
        // SAFETY: as above, and while the slice borrows the pages nobody can write in them.
        unsafe { slice::from_raw_parts(self.0.as_ptr().cast(), self.0.len() * PAGE) }
    }
}

/// Reads exactly `size` bytes from the start, into a buffer of whole pages.
fn read_whole(file: &File, buffer: &mut [u8], size: usize) -> io::Result<()> {
    let mut place = 0;
    while place < size {
        let bytes = file.seek_read(&mut buffer[place..], place as u64)?;
        // Reading straight from the drive, only the end can stop in the middle of a page.
        if bytes == 0 || (place + bytes < size && bytes % PAGE != 0) {
            return Err(differs(format!("it ended after {} bytes", place + bytes)));
        }
        place += bytes;
    }
    if place == size { Ok(()) } else { Err(differs(format!("it has more than {size} bytes"))) }
}

fn write_whole(file: &File, mut bytes: &[u8], mut place: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        let written = file.seek_write(bytes, place)?;
        if written == 0 {
            return Err(ErrorKind::WriteZero.into());
        }
        place += written as u64;
        bytes = &bytes[written..];
    }
    Ok(())
}

/// Reads the block that starts there, which has to be whole unless it is the last one.
///
/// Always from a multiple of the block, and into a whole one: that is what reading straight from the
/// drive asks for.
fn read_block(file: &File, block: &mut [u8], place: u64, end: u64) -> io::Result<usize> {
    let bytes = file.seek_read(block, place)?;
    let expected = (block.len() as u64).min(end - place);
    // Reading up to a point that is not the end, there may be more.
    if (bytes as u64) < expected {
        return Err(differs(format!("it ended after {} bytes", place + bytes as u64)));
    }
    Ok(expected as usize)
}

/// Reads a file from one point to another in a thread of its own, so that reading one drive and
/// writing in the other happen at the same time. `each` gets where the block goes, its room, and how
/// much of it counts, and says whether to go on.
pub(super) fn read_ahead<E>(
    request: &Request,
    file: &Arc<File>,
    start: u64,
    end: u64,
    failed: impl Fn(io::Error) -> E,
    mut each: impl FnMut(u64, &mut Pages, usize) -> Result<bool, E>,
) -> Result<(), E> {
    thread::scope(|scope| {
        let (full, arriving) = sync_channel(AHEAD);
        let (empty, used) = channel();
        for _ in 0..AHEAD {
            let _ = empty.send(Pages::new(BLOCK));
        }
        scope.spawn(move || {
            let mut read = blocks(request, Side::Source, file, end);
            let mut place = start;
            while place < end {
                // It only fails if the other side left before the end.
                let Ok(pages) = used.recv() else { return };
                let block = read(pages, place);
                place = block.as_ref().map_or(end, |&(_, bytes)| place + bytes as u64);
                if full.send(block).is_err() {
                    return;
                }
            }
        });
        let mut place = start;
        for block in arriving {
            let (mut pages, bytes) = block.map_err(&failed)?;
            if !each(place, &mut pages, bytes)? {
                break;
            }
            place += bytes as u64;
            let _ = empty.send(pages);
        }
        Ok(())
    })
}

/// Reads a file from one point to its end, block by block. Before each one, `ready` waits until it
/// can be read up to that point, and says whether to go on. `None` if it said no.
fn hash(
    start: u64,
    size: u64,
    ready: &dyn Fn(u64) -> bool,
    read: &mut dyn FnMut(Pages, u64) -> io::Result<(Pages, usize)>,
    sum: &mut Option<Sha256>,
) -> io::Result<Option<Hash>> {
    let mut pages = Pages::new(size.min(BLOCK as u64) as usize);
    let mut hasher = Hasher::new();
    let mut place = start;
    while place < size {
        if !ready((place + pages.bytes().len() as u64).min(size)) {
            return Ok(None);
        }
        let (mut full, bytes) = read(pages, place)?;
        hasher.update(&full.bytes()[..bytes]);
        if let Some(sum) = sum {
            sum.update(&full.bytes()[..bytes]);
        }
        place += bytes as u64;
        pages = full;
    }
    Ok(Some(hasher.finalize()))
}

pub(super) fn digest(
    request: &Request,
    side: Side,
    file: &Arc<File>,
    size: u64,
    read: &dyn Fn(u64),
) -> io::Result<Option<Hash>> {
    let mut blocks = blocks(request, side, file, size);
    let mut counted = |pages, place| {
        let (pages, bytes) = blocks(pages, place)?;
        read(bytes as u64);
        Ok((pages, bytes))
    };
    hash(0, size, &|_| !request.cancelled(), &mut counted, &mut None)
}

/// Reads the block that starts at each place, without waiting forever for the disk. The room comes
/// and goes with it.
pub(super) fn blocks(
    request: &Request,
    side: Side,
    file: &Arc<File>,
    end: u64,
) -> impl FnMut(Pages, u64) -> io::Result<(Pages, usize)> {
    move |mut pages, place| {
        let file = Arc::clone(file);
        ask(request, side, move || {
            let bytes = read_block(&file, pages.bytes(), place, end)?;
            Ok((pages, bytes))
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Announces a step, and stops if the listener or the person says so.
fn step(request: &Request, step: Step, stage: Stage, plan: &Plan) -> Result<(), Outcome> {
    request.checkpoint.reached(step, plan.destination).map_err(failed(stage, plan.destination))?;
    go_on(request)
}

fn go_on(request: &Request) -> Result<(), Outcome> {
    if request.cancelled() { Err(Outcome::Cancelled) } else { Ok(()) }
}

pub(super) fn failed(stage: Stage, path: &Path) -> impl Fn(io::Error) -> Outcome {
    move |error| {
        if patience::is_stopped(&error) {
            return Outcome::Cancelled;
        }
        Outcome::Failed { stage, path: path.to_owned(), error }
    }
}

pub(super) fn rejected(path: &Path, reason: Rejection) -> Outcome {
    Outcome::Rejected { path: path.to_owned(), reason }
}

fn differs(what: String) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what)
}

pub(super) fn is_taken(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS)
    )
}
