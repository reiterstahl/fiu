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
use super::{Leftover, Outcome, Rejection, Report, Request, Stage, Verify};
use crate::checkpoint::Step;
use crate::journal::Journal;
use crate::volume;
use crate::win32::{self, CopyEvent, Identity};
use blake3::{Hash, Hasher};
use std::collections::hash_map::RandomState;
use std::fs::{self, File, Metadata};
use std::hash::{BuildHasher, Hasher as _};
use std::io::{self, ErrorKind};
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use std::{mem, panic, slice, thread};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND, GENERIC_READ, GENERIC_WRITE,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES,
};

/// Every temporary starts with this, so that one left behind by a power cut can be recognised.
pub const TEMPORARY_PREFIX: &str = ".fiu-";

const BLOCK: usize = 1 << 20;
const PAGE: usize = 4096;
const WORTH_A_THREAD: u64 = 8 << 20;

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
        && let Err(error) =
            win32::open_folder(folder).and_then(|folder| win32::flush_folder(&folder))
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
    let source = Source::open(&source_path)?;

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
        return Report { outcome, leftover: None };
    }
    let plan = match plan(source_path, destination, relative, may_exist, over) {
        Ok(plan) => plan,
        Err(outcome) => return Report { outcome, leftover: None },
    };
    let mut temporary = Temporary::beside(destination, request.journal);
    match transfer(request, &plan, &mut temporary) {
        Ok(outcome) => Report { outcome, leftover: None },
        Err(outcome) => Report { outcome, leftover: temporary.discard() },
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
    let result = Source::open(source_path).and_then(|source| {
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
    let from = hash(&source.file, size, &ready, &|_| {});
    let from = from.map_err(failed(Stage::Comparing, source_path))?.ok_or(Outcome::Cancelled)?;
    let to = hash(&there, size, &ready, &|_| {});
    Ok(to.map_err(&at_destination)?.ok_or(Outcome::Cancelled)? == from)
}

/// Deletes the temporaries that earlier runs of this copy could not. Nobody else uses that prefix,
/// and nobody else is running this copy: its journal is ours.
pub(super) fn sweep(folder: &Path, journal: &Journal) -> Vec<Leftover> {
    let prefix = journal.prefix();
    let ours = |path: &Path| {
        path.file_name().is_some_and(|name| {
            name.as_encoded_bytes().starts_with(prefix.as_bytes())
                && name.as_encoded_bytes().ends_with(b".tmp")
        })
    };
    let entries = match folder.read_dir() {
        Ok(entries) => entries,
        Err(error) => return vec![Leftover { path: folder.to_owned(), error }],
    };
    let mut left = Vec::new();
    for path in entries.filter_map(|entry| Some(entry.ok()?.path())).filter(|path| ours(path)) {
        let deleted = File::options()
            .access_mode(DELETE | FILE_WRITE_ATTRIBUTES)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
            .and_then(|file| win32::delete(&file));
        left.extend(deleted.err().map(|error| Leftover { path, error }));
    }
    left
}

fn plan<'a>(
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
    Ok(Plan { source: Source::open(source_path)?, source_path, destination, relative, over })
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
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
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

    fn is_as_it_was(&self, path: &Path) -> bool {
        matches!(Self::at(path), Ok(Some(now)) if now.identity == self.identity
            && now.metadata.len() == self.metadata.len()
            && now.metadata.last_write_time() == self.metadata.last_write_time())
    }

    pub fn is_link(&self) -> bool {
        self.metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
}

/// What is arriving, and whether it is the very same file that is already there.
pub(super) fn look(path: &Path, there: &Seen) -> Result<(Metadata, bool), Outcome> {
    let source = Source::open(path)?;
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

    fn open(path: &Path) -> Result<Self, Outcome> {
        let at_source = failed(Stage::OpeningSource, path);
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
fn transfer(request: &Request, plan: &Plan, temporary: &mut Temporary) -> Result<Outcome, Outcome> {
    let total = plan.source.metadata.len();
    let verify = request.verify == Verify::Blake3;
    let follow = Mutex::new(request.progress.follow(total));
    if total <= BLOCK as u64 && win32::is_plain(&plan.source.file, &plan.source.metadata) {
        transfer_small(request, plan, temporary, &follow)?;
        let source = &plan.source.metadata;
        let attributes = Some(win32::plain_attributes(source));
        return publish(
            request,
            plan,
            temporary,
            &follow,
            Some(source.last_write_time()),
            attributes,
        );
    }
    let original = if verify {
        Some(fill_and_hash(request, plan, temporary, &follow)?)
    } else {
        fill(request, plan, temporary, &|done| lock(&follow).copied(done))?;
        None
    };
    step(request, Step::Copied, Stage::Copying, plan)?;

    let read_only = plan.source.metadata.permissions().readonly();
    let copy = temporary.hold(request, verify, read_only)?;
    let comparing = failed(Stage::Comparing, plan.destination);
    let size = copy.metadata().map_err(&comparing)?.len();
    if size != total {
        return Err(comparing(differs(format!("the copy has {size} bytes instead of {total}"))));
    }
    if let Some(original) = original {
        copy.sync_all().map_err(failed(Stage::Flushing, plan.destination))?;
        go_on(request)?;
        let copied = hash(copy, total, &|_| go_on(request).is_ok(), &|bytes| {
            lock(&follow).compared(bytes);
        });
        if copied.map_err(&comparing)?.ok_or(Outcome::Cancelled)? != original {
            return Err(comparing(differs("the copy is not the same as the source".into())));
        }
    }
    step(request, Step::Verified, Stage::Comparing, plan)?;

    // `CopyFile2` keeps the date and the attributes. The one about reading was only taken away to be
    // able to send the file to the drive.
    let attributes = read_only.then(|| win32::plain_attributes(&plan.source.metadata));
    publish(request, plan, temporary, &follow, None, attributes)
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
    write_whole(copy, &content.bytes()[..written])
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
    follow: &Mutex<Follow>,
    written: Option<u64>,
    attributes: Option<u32>,
) -> Result<Outcome, Outcome> {
    let publishing = failed(Stage::Publishing, plan.destination);
    let conflict = || Outcome::Conflict { path: plan.destination.to_owned() };
    let copy = temporary.file.as_ref().ok_or_else(|| publishing(ErrorKind::NotFound.into()))?;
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
    lock(follow).finish();
    request.progress.published(total);
    // The file is already published: whatever the listener says, that is what happened.
    let _ = request.checkpoint.reached(Step::Published, plan.destination);
    // If this is lost, the next run finds the file and compares it.
    if let Some(journal) = request.journal
        && let Ok(there) = copy.metadata()
    {
        journal.file(plan.relative, &plan.source.metadata, &there, verify);
    }
    Ok(Outcome::Published { bytes: total, compared: verify })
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
        let hash = hash(&plan.source.file, total, &|_| go_on(request).is_ok(), &read);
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
            hash(&plan.source.file, total, &ready, &read)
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
                CopyEvent::Opened { source, destination } => (|| {
                    let copying = failed(Stage::Copying, plan.destination);
                    temporary.identity = Some(win32::identity(&destination).map_err(&copying)?);
                    if win32::identity(&source).map_err(&copying)? != plan.source.identity {
                        return Err(copying(differs("the source was replaced".into())));
                    }
                    step(request, Step::TemporaryCreated, Stage::Copying, plan)
                })(),
                CopyEvent::Bytes(done) => {
                    copied(done);
                    go_on(request)
                }
            };
            match next {
                Ok(()) => true,
                Err(outcome) => {
                    stopped = Some(outcome);
                    false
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
    /// Known since Windows created it. Without this, nothing at that path is considered ours.
    identity: Option<Identity>,
    /// Open once the copy is complete.
    file: Option<File>,
}

impl Temporary {
    /// With a journal, its name tells which copy it belongs to.
    fn beside(destination: &Path, journal: Option<&Journal>) -> Self {
        let name = match journal {
            Some(journal) => format!("{}{:x}.tmp", journal.prefix(), journal.next_temporary()),
            None => format!("{TEMPORARY_PREFIX}{:016x}.tmp", random()),
        };
        Self { path: destination.with_file_name(name), identity: None, file: None }
    }

    /// Opens it so that nobody else can write, rename or delete it, and makes sure it is still ours.
    ///
    /// With `from_drive`, it can be sent to the drive and what is read comes from there, not from
    /// Windows' memory.
    fn hold(
        &mut self,
        request: &Request,
        from_drive: bool,
        read_only: bool,
    ) -> Result<&File, Outcome> {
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
        // An antivirus or an indexer may be looking at a file that has just appeared.
        let mut attempts = 0;
        let file = loop {
            match self.open(access, FILE_SHARE_READ, flags) {
                Err(e) if win32::is_busy(&e) && attempts < 40 => {
                    attempts += 1;
                    go_on(request)?;
                    thread::sleep(Duration::from_millis(50));
                }
                result => break result,
            }
        };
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

fn write_whole(file: &File, mut bytes: &[u8]) -> io::Result<()> {
    let mut place = 0;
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

/// Reads the whole file, block by block. Before each one, `ready` waits until it can be read up to
/// that point, and says whether to go on. `None` if it said no.
fn hash(
    file: &File,
    size: u64,
    ready: &dyn Fn(u64) -> bool,
    read: &dyn Fn(u64),
) -> io::Result<Option<Hash>> {
    let mut pages = Pages::new(size.min(BLOCK as u64) as usize);
    let buffer = pages.bytes();
    let mut hasher = Hasher::new();
    let mut place = 0;
    while place < size {
        if !ready((place + buffer.len() as u64).min(size)) {
            return Ok(None);
        }
        // Always from a multiple of the block, and for a whole block: only the end may be shorter.
        let bytes = file.seek_read(buffer, place)?;
        if bytes as u64 != (buffer.len() as u64).min(size - place) {
            return Err(differs(format!("it ended after {} bytes", place + bytes as u64)));
        }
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

fn is_taken(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS)
    )
}
