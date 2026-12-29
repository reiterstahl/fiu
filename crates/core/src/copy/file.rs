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
//! If anything goes wrong, the temporary is deleted only after confirming that it is ours.

use super::progress::Follow;
use super::{Leftover, Outcome, Rejection, Report, Request, Stage, Verify};
use crate::checkpoint::Step;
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
    ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SHARING_VIOLATION,
    GENERIC_READ, GENERIC_WRITE,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
};

/// Every temporary starts with this, so that one left behind by a power cut can be recognised.
pub const TEMPORARY_PREFIX: &str = ".fiu-";

const BLOCK: usize = 1 << 20;
const PAGE: usize = 4096;
const WORTH_A_THREAD: u64 = 8 << 20;

/// Copies one file whose folders may still not exist.
pub fn copy_file(request: &Request) -> Report {
    match locate(request) {
        Ok((source, destination)) => {
            let mut report = copy_one(request, &source, &destination, true);
            if let (Outcome::Published { compared: true, .. }, Some(folder)) =
                (&report.outcome, destination.parent())
                && let Err(error) = win32::open_folder(folder).and_then(|folder| folder.sync_all())
            {
                let (stage, path) = (Stage::Flushing, folder.to_owned());
                report.outcome = Outcome::Failed { stage, path, error };
            }
            report
        }
        Err(outcome) => Report { outcome, leftover: None },
    }
}

/// Looks at everything that can be known before creating anything, and then creates the folders that
/// are missing.
fn locate(request: &Request) -> Result<(PathBuf, PathBuf), Outcome> {
    let source_path = final_name(request.source)?;
    let destination = final_name(request.destination)?;
    let source = Source::open(&source_path)?;

    let at_destination = failed(Stage::CheckingDestination, &destination);
    if let Some(error) = existing(&destination)? {
        // Asking for no access at all works even on files that are in use.
        let file = File::options().access_mode(0).open(&destination);
        return Err(match file.and_then(|file| win32::identity(&file)) {
            Ok(identity) if identity == source.identity => {
                rejected(&destination, Rejection::SameFile)
            }
            _ => error,
        });
    }

    // The real folders, with no aliases, and in the form that has no length limit.
    let resolve = |path: &Path| {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        };
        Ok(fs::canonicalize(folder)?.join(name))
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

/// Copies one file between folders that exist, given by their real paths.
pub(super) fn copy_one(
    request: &Request,
    source_path: &Path,
    destination: &Path,
    may_exist: bool,
) -> Report {
    let plan = match plan(source_path, destination, may_exist) {
        Ok(plan) => plan,
        Err(outcome) => return Report { outcome, leftover: None },
    };
    request.progress.started(source_path);
    let mut temporary = Temporary::beside(destination);
    match transfer(request, &plan, &mut temporary) {
        Ok(outcome) => Report { outcome, leftover: None },
        Err(outcome) => Report { outcome, leftover: temporary.discard() },
    }
}

fn plan<'a>(
    source_path: &'a Path,
    destination: &'a Path,
    may_exist: bool,
) -> Result<Plan<'a>, Outcome> {
    if may_exist && let Some(outcome) = existing(destination)? {
        return Err(outcome);
    }
    Ok(Plan { source: Source::open(source_path)?, source_path, destination })
}

struct Plan<'a> {
    source: Source,
    source_path: &'a Path,
    destination: &'a Path,
}

/// A file that cannot change while this exists.
struct Source {
    file: File,
    identity: Identity,
    metadata: Metadata,
}

impl Source {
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
pub(super) fn final_name(path: &Path) -> Result<PathBuf, Outcome> {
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

    let publishing = failed(Stage::Publishing, plan.destination);
    // `CopyFile2` keeps every date but this one. The attribute was only taken away to be able to
    // send the file to the drive.
    let created = Some(plan.source.metadata.creation_time());
    let attributes = read_only.then(|| win32::plain_attributes(&plan.source.metadata));
    win32::dress(copy, created, None, attributes).map_err(&publishing)?;
    win32::rename_new(copy, plan.destination).map_err(|e| {
        if is_taken(&e) {
            Outcome::Conflict { path: plan.destination.to_owned() }
        } else {
            publishing(e)
        }
    })?;
    lock(&follow).finish();
    request.progress.published(total);
    // The file is already published: whatever the listener says, that is what happened.
    let _ = request.checkpoint.reached(Step::Published, plan.destination);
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
    let read = |bytes| lock(follow).compared(bytes);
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
                *temporary = Temporary::beside(plan.destination);
                continue;
            }
            Err(e) => Err(failed(Stage::Copying, plan.destination)(e)),
        };
    }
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
    fn beside(destination: &Path) -> Self {
        // The standard library seeds this from the system's random numbers.
        let random = RandomState::new().build_hasher().finish();
        let name = format!("{TEMPORARY_PREFIX}{random:016x}.tmp");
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
            (GENERIC_READ | DELETE | FILE_WRITE_ATTRIBUTES, 0)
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
                Err(e)
                    if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
                        && attempts < 40 =>
                {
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
struct Page(#[expect(dead_code, reason = "read through the slice in `hash`")] [u8; PAGE]);

/// Reads the whole file, block by block. Before each one, `ready` waits until it can be read up to
/// that point, and says whether to go on. `None` if it said no.
fn hash(
    file: &File,
    size: u64,
    ready: &dyn Fn(u64) -> bool,
    read: &dyn Fn(u64),
) -> io::Result<Option<Hash>> {
    let block = size.div_ceil(PAGE as u64).min((BLOCK / PAGE) as u64) as usize;
    let mut pages = vec![Page([0; PAGE]); block];
    // SAFETY: a `Page` is exactly its bytes, with no padding, and they are all initialized. The slice
    // borrows `pages`, which is not used in any other way.
    let buffer =
        unsafe { slice::from_raw_parts_mut(pages.as_mut_ptr().cast::<u8>(), block * PAGE) };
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
