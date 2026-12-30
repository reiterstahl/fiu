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
//! If anything goes wrong, the temporary is deleted only after confirming that it is ours.

use super::progress::Follow;
use super::{Doing, Leftover, Outcome, Rejection, Report, Request, Stage, Verify};
use crate::checkpoint::Step;
use crate::cloud;
use crate::journal::Journal;
use crate::volume;
use crate::win32::{self, CopyEvent, Identity, Next};
use blake3::{Hash, Hasher};
use std::collections::hash_map::RandomState;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::hash::{BuildHasher, Hasher as _};
use std::io::{self, ErrorKind};
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, sync_channel};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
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

const BLOCK: usize = 1 << 20;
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
    let mut report = copy_one(request, source, destination, Path::new(""), true, None);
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
    let source = Source::open(request, &source_path)?;

    let at_destination = failed(Stage::CheckingDestination, &destination);
    if let Some(error) = existing(&destination)? {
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
fn existing(destination: &Path) -> Result<Option<Outcome>, Outcome> {
    match fs::symlink_metadata(destination) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(Stage::CheckingDestination, destination)(e)),
        Ok(found) if found.is_dir() => {
            Ok(Some(rejected(destination, Rejection::DestinationIsFolder)))
        }
        Ok(_) => Ok(Some(Outcome::Conflict { path: destination.to_owned() })),
    }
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
    let plan = match plan(request, source_path, destination, relative, may_exist, over) {
        Ok(plan) => plan,
        Err(outcome) => return Report { outcome, leftover: None },
    };
    let size = plan.source.file_size();
    let follow = Mutex::new(request.progress.follow(source_path, size, Doing::Copying));
    let mut temporary = Temporary::of(&plan, request);
    let result = transfer(request, &plan, &mut temporary, &follow);
    let mut follow = lock(&follow);
    match result {
        Ok(outcome) => {
            follow.publish();
            Report { outcome, leftover: temporary.abandoned }
        }
        Err(outcome) if temporary.is_known && is_for_later(request, &plan, &outcome) => {
            temporary.keep();
            follow.postpone();
            Report { outcome, leftover: None }
        }
        Err(outcome) => Report { outcome, leftover: temporary.discard() },
    }
}

/// Before anything is created at the destination, so that there is nothing to clean if it fails.
fn download(request: &Request, path: &Path, size: u64) -> Result<(), Outcome> {
    let _follow = request.progress.follow(path, size, Doing::Downloading);
    let is_here = cloud::bring(path, &|| !request.cancelled());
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
    let is_gone = |path| !volume::is_present(volume::root(path));
    match outcome {
        Outcome::Cancelled => request.control.is_postponed(),
        Outcome::Failed { error, .. } => {
            win32::is_busy(error) || is_gone(plan.source_path) || is_gone(plan.destination)
        }
        _ => false,
    }
}

/// Whether an earlier run of this same copy left this file done. `None` if there is nothing there.
fn confirm(
    request: &Request,
    journal: &Journal,
    source_path: &Path,
    destination: &Path,
    relative: &Path,
) -> Option<Outcome> {
    let there = fs::symlink_metadata(destination).ok()?;
    if there.is_dir() || there.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return None;
    }
    if let Ok(now) = fs::symlink_metadata(source_path)
        && journal.is_done(relative, &now, &there)
    {
        return Some(Outcome::Confirmed { bytes: there.len() });
    }
    // It was published just before the end, or it is not ours, or something changed since then. The
    // content decides, and in any case nothing is touched.
    let result = Source::open(request, source_path).and_then(|source| {
        let same = has_same_content(request, &source, source_path, destination)?;
        Ok(if same {
            journal.file(relative, &source.metadata, &there, true);
            Outcome::Confirmed { bytes: there.len() }
        } else {
            Outcome::Conflict { path: destination.to_owned() }
        })
    });
    Some(result.unwrap_or_else(|outcome| outcome))
}

/// Compares the source with a file that is not a temporary, read from the drive.
fn has_same_content(
    request: &Request,
    source: &Source,
    source_path: &Path,
    destination: &Path,
) -> Result<bool, Outcome> {
    let at_destination = failed(Stage::Comparing, destination);
    let there = File::options()
        .access_mode(GENERIC_READ)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_NO_BUFFERING)
        .open(destination)
        .map_err(&at_destination)?;
    if win32::identity(&there).map_err(&at_destination)? == source.identity {
        return Err(rejected(destination, Rejection::SameFile));
    }
    let size = source.metadata.len();
    if there.metadata().map_err(&at_destination)?.len() != size {
        return Ok(false);
    }
    let ready = |_| go_on(request).is_ok();
    let from = hash(&source.file, 0, size, &ready, &|_| {});
    let from = from.map_err(failed(Stage::Comparing, source_path))?.ok_or(Outcome::Cancelled)?;
    let to = hash(&there, 0, size, &ready, &|_| {});
    Ok(to.map_err(&at_destination)?.ok_or(Outcome::Cancelled)? == from)
}

/// Deletes the temporaries that earlier runs of this copy could not. Nobody else uses that prefix,
/// and nobody else is running this copy: its journal is ours. `relative` is the same folder from the
/// root of the copy, or `None` if a file is copied on its own.
pub(super) fn sweep(folder: &Path, relative: Option<&Path>, journal: &Journal) -> Vec<Leftover> {
    let prefix = journal.prefix();
    let ours = |path: &Path| {
        path.file_name().is_some_and(|name| {
            name.as_encoded_bytes().starts_with(prefix.as_bytes())
                && name.as_encoded_bytes().ends_with(b".tmp")
                // The ones that are halfway wait for their file.
                && !journal.may_need(relative, name)
        })
    };
    let entries = match folder.read_dir() {
        Ok(entries) => entries,
        Err(error) => return vec![Leftover { path: folder.to_owned(), error }],
    };
    let mut left = Vec::new();
    for path in entries.filter_map(|entry| Some(entry.ok()?.path())).filter(|path| ours(path)) {
        left.extend(delete(&path).err().map(|error| Leftover { path, error }));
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
) -> Result<Plan<'a>, Outcome> {
    if may_exist
        && over.is_none()
        && let Some(outcome) = existing(destination)?
    {
        return Err(outcome);
    }
    Ok(Plan {
        source: Source::open(request, source_path)?,
        source_path,
        destination,
        relative,
        over,
    })
}

struct Plan<'a> {
    source: Source,
    source_path: &'a Path,
    destination: &'a Path,
    relative: &'a Path,
    /// What somebody agreed to replace.
    over: Option<&'a Seen>,
}

/// A file as it was when somebody looked at it.
pub(super) struct Seen {
    identity: Identity,
    pub metadata: Metadata,
}

impl Seen {
    /// `None` if there is nothing with that name.
    pub fn at(path: &Path) -> Result<Option<Self>, Outcome> {
        let looked = File::options()
            .access_mode(FILE_READ_ATTRIBUTES)
            // The second one is only for folders.
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .and_then(|file| {
                Ok(Self { identity: win32::identity(&file)?, metadata: file.metadata()? })
            });
        match looked {
            Ok(seen) => Ok(Some(seen)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failed(Stage::CheckingDestination, path)(e)),
        }
    }

    pub fn is_as_it_was(&self, path: &Path) -> bool {
        matches!(Self::at(path), Ok(Some(now)) if now.identity == self.identity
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
pub(super) fn look(path: &Path, there: &Seen) -> Result<(Metadata, bool), Outcome> {
    // Without asking to read it: it may be in the cloud, and nobody has decided yet.
    let source = Seen::at(path)?.ok_or_else(|| rejected(path, Rejection::SourceMissing))?;
    if source.is_link() {
        return Err(rejected(path, Rejection::SourceIsLink));
    }
    Ok((source.metadata, source.identity == there.identity))
}

/// A file that cannot change while this exists.
struct Source {
    file: File,
    identity: Identity,
    metadata: Metadata,
}

impl Source {
    fn file_size(&self) -> u64 {
        self.metadata.len()
    }

    fn open(request: &Request, path: &Path) -> Result<Self, Outcome> {
        let at_source = failed(Stage::OpeningSource, path);
        // Opening it to read is already asking for it.
        if request.progress.has_away()
            && let Ok(found) = fs::symlink_metadata(path)
            && cloud::is_away(&found)
        {
            download(request, path, found.len())?;
        }
        let file = File::options()
            .access_mode(GENERIC_READ)
            // Others may read it. Nobody can write, rename or delete it until we finish.
            .share_mode(FILE_SHARE_READ)
            // Opens a link itself, not what it points to.
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound => rejected(path, Rejection::SourceMissing),
                _ => at_source(e),
            })?;
        let metadata = file.metadata().map_err(&at_source)?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(rejected(path, Rejection::SourceIsLink));
        }
        let identity = win32::identity(&file).map_err(&at_source)?;
        Ok(Self { file, identity, metadata })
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
    plan: &Plan,
    temporary: &mut Temporary,
    follow: &Mutex<Follow>,
) -> Result<Outcome, Outcome> {
    let total = plan.source.metadata.len();
    let verify = request.verify == Verify::Blake3;
    let dressed = |temporary: &Temporary, stripped| {
        let source = &plan.source.metadata;
        let attributes = Some(win32::plain_attributes(source));
        publish(request, plan, temporary, Some(source.last_write_time()), attributes, stripped)
    };
    if let Some(place) = take_up(request, plan, temporary, follow)? {
        go_from(request, plan, temporary, follow, place)?;
        let stripped = is_stripped(plan, temporary)?;
        return dressed(temporary, stripped);
    }
    if total <= BLOCK as u64 && win32::is_plain(&plan.source.file, &plan.source.metadata) {
        transfer_small(request, plan, temporary, follow)?;
        return dressed(temporary, false);
    }
    let original = if verify {
        Some(fill_and_hash(request, plan, temporary, follow)?)
    } else {
        fill(request, plan, temporary, &|done| lock(follow).copied(done))?;
        None
    };
    step(request, Step::Copied, Stage::Copying, plan)?;

    let read_only = plan.source.metadata.permissions().readonly();
    temporary.hold(verify, read_only)?;
    let comparing = failed(Stage::Comparing, plan.destination);
    let copy = temporary.opened().map_err(&comparing)?;
    let size = copy.metadata().map_err(&comparing)?.len();
    if size != total {
        return Err(comparing(differs(format!("the copy has {size} bytes instead of {total}"))));
    }
    if let Some(original) = original {
        compare(request, plan, copy, follow, 0, original)?;
        compare_streams(plan, copy, &temporary.path).map_err(&comparing)?;
    }
    step(request, Step::Verified, Stage::Comparing, plan)?;

    // `CopyFile2` keeps the date and the attributes. The one about reading was only taken away to be
    // able to send the file to the drive.
    let attributes = read_only.then(|| win32::plain_attributes(&plan.source.metadata));
    let stripped = is_stripped(plan, temporary)?;
    publish(request, plan, temporary, None, attributes, stripped)
}

/// Whether the source has other streams that the copy could not keep. Windows leaves them behind
/// without a word.
fn is_stripped(plan: &Plan, temporary: &Temporary) -> Result<bool, Outcome> {
    let copy = temporary.opened().map_err(failed(Stage::Copying, plan.destination))?;
    let has_more = win32::has_more(&plan.source.file);
    Ok(has_more.map_err(failed(Stage::Copying, plan.source_path))? && !win32::keeps_streams(copy))
}

/// Sends the copy to the drive and reads it back from there, from one point to the end.
fn compare(
    request: &Request,
    plan: &Plan,
    copy: &File,
    follow: &Mutex<Follow>,
    start: u64,
    original: Hash,
) -> Result<(), Outcome> {
    let comparing = failed(Stage::Comparing, plan.destination);
    copy.sync_all().map_err(failed(Stage::Flushing, plan.destination))?;
    go_on(request)?;
    lock(follow).now(Doing::Checking);
    let ready = |_| go_on(request).is_ok();
    let copied = hash(copy, start, plan.source.file_size(), &ready, &|bytes| {
        lock(follow).compared(bytes);
    });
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
) -> Result<Option<u64>, Outcome> {
    if !temporary.is_known {
        return Ok(None);
    }
    let (total, copying) = (plan.source.file_size(), failed(Stage::Copying, plan.destination));
    lock(follow).now(Doing::Recovering);
    let is_there = patiently_for(UNTIL_LET_GO, &|| go_on(request).is_ok(), || temporary.reopen());
    go_on(request)?;
    let mut anew = || {
        lock(follow).now(Doing::Copying);
        let new = Temporary::beside(plan.destination, request.journal);
        mem::replace(temporary, new)
    };
    match is_there {
        // Now it needs Windows to copy it, and Windows only knows how to do it whole.
        Ok(true) if !win32::is_almost_plain(&plan.source.file, &plan.source.metadata) => {
            return match anew().discard() {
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
    let copy = temporary.opened().map_err(&copying)?;
    let there = copy.metadata().map_err(&copying)?.len();
    // The last block may be shorter, but only if it is also the last one of the source.
    let end = if there < total { there - there % BLOCK as u64 } else { total };
    let (mut same, mut pages) = (0, Pages::new(BLOCK));
    let at_source = failed(Stage::Copying, plan.source_path);
    read_ahead(&plan.source.file, 0, end, at_source, |place, block, bytes| {
        go_on(request)?;
        // If it cannot be read, it is written again.
        let is_same = copy
            .seek_read(pages.bytes(), place)
            .is_ok_and(|read| read >= bytes && pages.bytes()[..bytes] == block[..bytes]);
        if is_same {
            same = place + bytes as u64;
            lock(follow).kept(bytes as u64);
        }
        Ok(is_same)
    })?;
    Ok(Some(same))
}

/// Copies from one point to the end, and checks that part. What is before is already known to be
/// fine.
fn go_from(
    request: &Request,
    plan: &Plan,
    temporary: &Temporary,
    follow: &Mutex<Follow>,
    start: u64,
) -> Result<(), Outcome> {
    let (total, copying) = (plan.source.file_size(), failed(Stage::Copying, plan.destination));
    let verify = request.verify == Verify::Blake3;
    let copy = temporary.opened().map_err(&copying)?;
    lock(follow).now(Doing::Copying);
    // If it does not fit, it is better to know now.
    copy.set_len(total).map_err(&copying)?;
    let mut original = Hasher::new();
    let at_source = failed(Stage::Copying, plan.source_path);
    read_ahead(&plan.source.file, start, total, at_source, |place, block, bytes| {
        go_on(request)?;
        if verify {
            original.update(&block[..bytes]);
        }
        // Straight to the drive it can only be written in whole pages.
        let whole = bytes.next_multiple_of(PAGE);
        block[bytes..whole].fill(0);
        write_whole(copy, &block[..whole], place).map_err(&copying)?;
        lock(follow).copied(place + bytes as u64 - start);
        Ok(true)
    })?;
    copy.set_len(total).map_err(&copying)?;
    if win32::keeps_streams(copy) {
        copy_streams(plan, &temporary.path).map_err(&copying)?;
    }
    step(request, Step::Copied, Stage::Copying, plan)?;
    if verify {
        compare(request, plan, copy, follow, start, original.finalize())?;
        compare_streams(plan, copy, &temporary.path)
            .map_err(failed(Stage::Comparing, plan.destination))?;
    }
    step(request, Step::Verified, Stage::Comparing, plan)
}

/// A stream of both files, by the name that goes after theirs.
fn both(plan: &Plan, copy: &Path, stream: &OsStr) -> [OsString; 2] {
    [plan.source_path, copy].map(|path| {
        let mut path = path.as_os_str().to_owned();
        path.push(stream);
        path
    })
}

/// Reads back the other streams too. If the drive does not have such a thing there is nothing to
/// compare: Windows leaves them behind, as everybody does.
fn compare_streams(plan: &Plan, copy: &File, path: &Path) -> io::Result<()> {
    let streams = win32::streams(&plan.source.file)?;
    if streams.is_empty() || !win32::keeps_streams(copy) {
        return Ok(());
    }
    for (name, size) in streams {
        let [from, to] = both(plan, path, &name);
        let from = File::open(from)?;
        let to = File::options().read(true).custom_flags(FILE_FLAG_NO_BUFFERING).open(to)?;
        let same = to.metadata()?.len() == size
            && hash(&from, 0, size, &|_| true, &|_| {})? == hash(&to, 0, size, &|_| true, &|_| {})?;
        if !same {
            let name = name.to_string_lossy();
            return Err(differs(format!("the stream {name} is not the same as in the source")));
        }
    }
    Ok(())
}

/// What a file has besides its content, such as the note that says that it came from the internet.
fn copy_streams(plan: &Plan, copy: &Path) -> io::Result<()> {
    for (name, _) in win32::streams(&plan.source.file)? {
        let [from, to] = both(plan, copy, &name);
        let mut to = File::create(to)?;
        io::copy(&mut File::open(from)?, &mut to)?;
        to.sync_all()?;
    }
    Ok(())
}

/// A file that fits in memory at once, and that is only its content.
fn transfer_small(
    request: &Request,
    plan: &Plan,
    temporary: &mut Temporary,
    follow: &Mutex<Follow>,
) -> Result<(), Outcome> {
    let total = plan.source.metadata.len() as usize;
    let verify = request.verify == Verify::Blake3;
    let mut content = Pages::new(total);
    read_whole(&plan.source.file, content.bytes(), total)
        .map_err(failed(Stage::Copying, plan.source_path))?;

    let copying = failed(Stage::Copying, plan.destination);
    let copy = loop {
        match temporary.create(if verify { FILE_FLAG_NO_BUFFERING } else { 0 }) {
            // Somebody has a file with that name. It is not ours: try another name.
            Err(e) if is_taken(&e) => {
                *temporary = Temporary::beside(plan.destination, request.journal);
            }
            result => break result.map_err(&copying)?,
        }
    };
    step(request, Step::TemporaryCreated, Stage::Copying, plan)?;
    // Straight to the drive it can only be written in whole pages. What is left over is cut after.
    let written = if verify { content.bytes().len() } else { total };
    write_whole(copy, &content.bytes()[..written], 0)
        .and_then(|()| if written == total { Ok(()) } else { copy.set_len(total as u64) })
        .map_err(&copying)?;
    lock(follow).copied(total as u64);
    step(request, Step::Copied, Stage::Copying, plan)?;
    if verify {
        copy.sync_all().map_err(failed(Stage::Flushing, plan.destination))?;
        let comparing = failed(Stage::Comparing, plan.destination);
        let mut there = Pages::new(total);
        read_whole(copy, there.bytes(), total).map_err(&comparing)?;
        if there.bytes()[..total] != content.bytes()[..total] {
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
    temporary: &Temporary,
    written: Option<u64>,
    attributes: Option<u32>,
    stripped: bool,
) -> Result<Outcome, Outcome> {
    let publishing = failed(Stage::Publishing, plan.destination);
    let conflict = || Outcome::Conflict { path: plan.destination.to_owned() };
    let copy = temporary.opened().map_err(&publishing)?;
    let created = Some(plan.source.metadata.creation_time());
    win32::dress(copy, created, written, attributes).map_err(&publishing)?;
    match plan.over {
        None => win32::rename_new(copy, plan.destination),
        // Somebody agreed to replace what they saw, not what may be there now.
        Some(seen) if !seen.is_as_it_was(plan.destination) => return Err(conflict()),
        Some(_) => win32::rename_over(copy, plan.destination),
    }
    .map_err(|e| if is_taken(&e) { conflict() } else { publishing(e) })?;

    let (total, verify) = (plan.source.metadata.len(), request.verify == Verify::Blake3);
    // The file is already published: whatever the listener says, that is what happened.
    let _ = request.checkpoint.reached(Step::Published, plan.destination);
    // If this is lost, the next run finds the file and compares it.
    if let Some(journal) = request.journal
        && let Ok(there) = copy.metadata()
    {
        journal.file(plan.relative, &plan.source.metadata, &there, verify);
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
) -> Result<Hash, Outcome> {
    let total = plan.source.metadata.len();
    let read = |_| {};
    let at_source = failed(Stage::Comparing, plan.source_path);
    // A thread costs more than reading a small file again from memory.
    if total < WORTH_A_THREAD {
        fill(request, plan, temporary, &|done| lock(follow).copied(done))?;
        let hash = hash(&plan.source.file, 0, total, &|_| go_on(request).is_ok(), &read);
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
            hash(&plan.source.file, 0, total, &ready, &read)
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

struct OnDrop<F: Fn()>(F);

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
        let result = win32::copy_new(plan.source_path, &temporary.path, &mut |event| {
            let next = match event {
                // If a drive went away, what is halfway is fine.
                CopyEvent::Failed if temporary.is_known => return Next::Stop,
                CopyEvent::Failed => return Next::GoOn,
                CopyEvent::Opened { source, destination } => (|| {
                    let copying = failed(Stage::Copying, plan.destination);
                    temporary.identity = Some(win32::identity(&destination).map_err(&copying)?);
                    if win32::identity(&source).map_err(&copying)? != plan.source.identity {
                        return Err(copying(differs("the source was replaced".into())));
                    }
                    // From here on it is worth keeping, however this ends.
                    if let Some(journal) = request.journal
                        && plan.source.file_size() >= BIG
                        && win32::is_almost_plain(&plan.source.file, &plan.source.metadata)
                    {
                        let mut head = Pages::new(BLOCK);
                        read_block(&plan.source.file, head.bytes(), 0, BLOCK as u64)
                            .map_err(failed(Stage::Copying, plan.source_path))?;
                        temporary.head = Some(head);
                        journal.began(plan.relative, temporary.number);
                        temporary.is_known = true;
                    }
                    step(request, Step::TemporaryCreated, Stage::Copying, plan)
                })(),
                CopyEvent::Bytes(done) => {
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
            Err(e)
                if e.kind() == ErrorKind::StorageFull
                    && volume::is_too_big(
                        volume::root(plan.destination),
                        plan.source.file_size(),
                    ) =>
            {
                Err(rejected(plan.destination, Rejection::TooBigForDrive))
            }
            Err(e) => Err(failed(Stage::Copying, plan.destination)(e)),
        };
    }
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
    /// How the file begins. When Windows stops in the middle of a copy, it uses that place for its
    /// own notes.
    head: Option<Pages>,
    /// The one that was going to be used instead, and that somebody else has open.
    abandoned: Option<Leftover>,
}

impl Temporary {
    /// With a journal, its name tells which copy it belongs to.
    fn beside(destination: &Path, journal: Option<&Journal>) -> Self {
        let number = journal.map_or_else(random, Journal::next_temporary);
        let name = match journal {
            Some(journal) => journal.temporary(number),
            None => format!("{TEMPORARY_PREFIX}{number:016x}.tmp"),
        };
        let path = destination.with_file_name(name);
        Self {
            path,
            number,
            is_known: false,
            identity: None,
            file: None,
            head: None,
            abandoned: None,
        }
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
                    identity: None,
                    file: None,
                    head: None,
                    abandoned: None,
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

    /// Leaves it for another run, with everything that was written already in the drive. If that
    /// fails, the next one will notice when it compares it.
    fn keep(mut self) {
        let _ = (|| {
            if let Some(file) = self.file.take() {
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
    fn hold(&mut self, from_drive: bool, read_only: bool) -> Result<&File, Outcome> {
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
        let file = file.map_err(failed(Stage::Comparing, &self.path))?;
        Ok(self.file.insert(file))
    }

    /// Creates it empty, and nobody else can write, rename or delete it from the first moment.
    fn create(&mut self, flags: u32) -> io::Result<&File> {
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
        Ok(self.file.insert(file))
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
struct Pages(Vec<Page>);

impl Pages {
    fn new(bytes: usize) -> Self {
        Self(vec![Page([0; PAGE]); bytes.div_ceil(PAGE)])
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: a `Page` is exactly its bytes, with no padding, and they are all initialized. The
        // slice borrows the pages, so nobody can use them in any other way.
        unsafe { slice::from_raw_parts_mut(self.0.as_mut_ptr().cast(), self.0.len() * PAGE) }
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
fn read_ahead(
    file: &File,
    start: u64,
    end: u64,
    failed: impl Fn(io::Error) -> Outcome,
    mut each: impl FnMut(u64, &mut [u8], usize) -> Result<bool, Outcome>,
) -> Result<(), Outcome> {
    thread::scope(|scope| {
        let (full, arriving) = sync_channel(AHEAD);
        let (empty, used) = channel();
        for _ in 0..AHEAD {
            let _ = empty.send(Pages::new(BLOCK));
        }
        scope.spawn(move || {
            let mut place = start;
            while place < end {
                // It only fails if the other side left before the end.
                let Ok(mut pages) = used.recv() else { return };
                let read = read_block(file, pages.bytes(), place, end);
                place = read.as_ref().map_or(end, |&bytes| place + bytes as u64);
                if full.send(read.map(|bytes| (pages, bytes))).is_err() {
                    return;
                }
            }
        });
        let mut place = start;
        for block in arriving {
            let (mut pages, bytes) = block.map_err(&failed)?;
            if !each(place, pages.bytes(), bytes)? {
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
    file: &File,
    start: u64,
    size: u64,
    ready: &dyn Fn(u64) -> bool,
    read: &dyn Fn(u64),
) -> io::Result<Option<Hash>> {
    let mut pages = Pages::new(size.min(BLOCK as u64) as usize);
    let buffer = pages.bytes();
    let mut hasher = Hasher::new();
    let mut place = start;
    while place < size {
        if !ready((place + buffer.len() as u64).min(size)) {
            return Ok(None);
        }
        let bytes = read_block(file, buffer, place, size)?;
        hasher.update(&buffer[..bytes]);
        read(bytes as u64);
        place += bytes as u64;
    }
    Ok(Some(hasher.finalize()))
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
    move |error| Outcome::Failed { stage, path: path.to_owned(), error }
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
