//! Copies one file so that its final name only ever holds the whole thing.
//!
//! 1. The source is opened so that nobody can change it, and both ends are checked before anything
//!    is created.
//! 2. The bytes go to a temporary file next to the destination.
//! 3. The temporary is opened so that nobody else can write, rename or delete it. Through that same
//!    handle it is compared with the source and given its final name, which fails if the name is
//!    taken. There is no moment in between when somebody could swap it.
//!
//! If anything goes wrong, the temporary is deleted only after confirming that it is ours.

use crate::checkpoint::{Checkpoint, Step};
use crate::win32::{self, CopyEvent, Identity};
use blake3::{Hash, Hasher};
use std::collections::hash_map::RandomState;
use std::fmt;
use std::fs::{self, File, FileTimes, Metadata};
use std::hash::{BuildHasher, Hasher as _};
use std::io::{self, ErrorKind, Read, Seek};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SHARING_VIOLATION,
    GENERIC_READ,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES,
};

/// Every temporary starts with this, so that one left behind by a power cut can be recognised.
pub const TEMPORARY_PREFIX: &str = ".fiu-";

const BLOCK: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verify {
    /// Reads both files again and compares their BLAKE3 hashes.
    Blake3,
    /// Only compares their sizes.
    None,
}

/// Bytes done so far in each stage.
#[derive(Clone, Copy, Debug)]
pub enum Progress {
    Copying { done: u64, total: u64 },
    Comparing { done: u64, total: u64 },
}

pub struct Request<'a> {
    pub source: &'a Path,
    /// The exact final path, not the folder to put it in. Missing folders are created.
    pub destination: &'a Path,
    pub verify: Verify,
    /// Set it to true, from any thread, to stop.
    pub cancel: &'a AtomicBool,
    pub progress: &'a (dyn Fn(Progress) + Sync),
    pub checkpoint: &'a dyn Checkpoint,
}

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

#[derive(Debug)]
pub enum Rejection {
    SourceMissing,
    SourceIsFolder,
    SourceIsLink,
    DestinationIsFolder,
    SameFile,
    BadName,
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::SourceMissing => "the source does not exist",
            Self::SourceIsFolder => "the source is a folder, and only files can be copied for now",
            Self::SourceIsLink => "the source is a link or another kind of redirection",
            Self::DestinationIsFolder => "the destination is a folder: write the file's name too",
            Self::SameFile => "source and destination are the same file",
            Self::BadName => "this is not a valid file name",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    OpeningSource,
    CheckingDestination,
    Copying,
    Comparing,
    Publishing,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::OpeningSource => "opening the source",
            Self::CheckingDestination => "checking the destination",
            Self::Copying => "copying",
            Self::Comparing => "comparing the copy with the source",
            Self::Publishing => "giving the copy its final name",
        })
    }
}

pub fn copy_file(request: &Request) -> Report {
    let plan = match prepare(request) {
        Ok(plan) => plan,
        Err(outcome) => return Report { outcome, leftover: None },
    };
    let mut temporary = Temporary::beside(&plan.destination);
    match transfer(request, &plan, &mut temporary) {
        Ok(outcome) => Report { outcome, leftover: None },
        Err(outcome) => Report { outcome, leftover: temporary.discard() },
    }
}

/// Both ends, checked. The source cannot change while this exists.
struct Plan {
    source: File,
    source_path: PathBuf,
    source_identity: Identity,
    metadata: Metadata,
    destination: PathBuf,
}

/// Looks at everything that can be known before creating anything.
fn prepare(request: &Request) -> Result<Plan, Outcome> {
    let source_path = final_name(request.source)?;
    let destination = final_name(request.destination)?;

    let at_source = failed(Stage::OpeningSource, &source_path);
    let source = File::options()
        .access_mode(GENERIC_READ)
        // Others may read it. Nobody can write, rename or delete it until we finish.
        .share_mode(FILE_SHARE_READ)
        // Opens a link itself, not what it points to, and allows opening folders to recognise them.
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(&source_path)
        .map_err(|e| match e.kind() {
            ErrorKind::NotFound => rejected(&source_path, Rejection::SourceMissing),
            _ => at_source(e),
        })?;
    let metadata = source.metadata().map_err(&at_source)?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(rejected(&source_path, Rejection::SourceIsLink));
    }
    if metadata.is_dir() {
        return Err(rejected(&source_path, Rejection::SourceIsFolder));
    }
    let source_identity = win32::identity(&source).map_err(&at_source)?;

    // Whether the name is free is decided at the end, when publishing. This only avoids copying for
    // nothing, and tells apart a file that would be copied onto itself.
    let at_destination = failed(Stage::CheckingDestination, &destination);
    match fs::symlink_metadata(&destination) {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(at_destination(e)),
        Ok(found) if found.is_dir() => {
            return Err(rejected(&destination, Rejection::DestinationIsFolder));
        }
        Ok(_) => {
            // Asking for no access at all works even on files that are in use.
            let existing = File::options().access_mode(0).open(&destination);
            let same = existing.and_then(|file| win32::identity(&file));
            return Err(match same {
                Ok(identity) if identity == source_identity => {
                    rejected(&destination, Rejection::SameFile)
                }
                _ => Outcome::Conflict { path: destination.clone() },
            });
        }
    }

    // The real folders, with no aliases, and in the form that has no length limit.
    let resolve = |path: &Path| {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        };
        Ok(fs::canonicalize(folder)?.join(name))
    };
    let source_path = resolve(&source_path).map_err(&at_source)?;
    if let Some(folder) = destination.parent() {
        fs::create_dir_all(folder).map_err(&at_destination)?;
    }
    let destination = resolve(&destination).map_err(&at_destination)?;
    Ok(Plan { source, source_path, source_identity, metadata, destination })
}

/// The path as Windows will understand it, if it can name a file.
fn final_name(path: &Path) -> Result<PathBuf, Outcome> {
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
    let total = plan.metadata.len();
    fill(request, plan, temporary)?;
    step(request, Step::Copied, Stage::Copying, plan)?;

    let copy = temporary.hold(request)?;
    let comparing = failed(Stage::Comparing, &plan.destination);
    let size = copy.metadata().map_err(&comparing)?.len();
    if size != total {
        return Err(comparing(differs(format!("the copy has {size} bytes instead of {total}"))));
    }
    let compared = request.verify == Verify::Blake3;
    if compared {
        let mut done = 0;
        let mut hash = |file: &File, path: &Path| {
            hash(file, request.cancel, &mut |bytes| {
                done += bytes;
                (request.progress)(Progress::Comparing { done, total: total * 2 });
            })
            .map_err(failed(Stage::Comparing, path))?
            .ok_or(Outcome::Cancelled)
        };
        let original = hash(&plan.source, &plan.source_path)?;
        let copied = hash(copy, &plan.destination)?;
        if original != copied {
            return Err(comparing(differs("the copy is not the same as the source".into())));
        }
    }
    step(request, Step::Verified, Stage::Comparing, plan)?;

    let publishing = failed(Stage::Publishing, &plan.destination);
    // `CopyFile2` keeps every date but this one.
    let created = plan.metadata.created().map_err(&publishing)?;
    copy.set_times(FileTimes::new().set_created(created)).map_err(&publishing)?;
    win32::rename_new(copy, &plan.destination).map_err(|e| {
        if is_taken(&e) {
            Outcome::Conflict { path: plan.destination.clone() }
        } else {
            publishing(e)
        }
    })?;
    // The file is already published: whatever the listener says, that is what happened.
    let _ = request.checkpoint.reached(Step::Published, &plan.destination);
    Ok(Outcome::Published { bytes: total, compared })
}

/// Creates the temporary and copies everything into it.
fn fill(request: &Request, plan: &Plan, temporary: &mut Temporary) -> Result<(), Outcome> {
    let total = plan.metadata.len();
    loop {
        // Why we asked Windows to stop, if we did.
        let mut stopped = None;
        let result = win32::copy_new(&plan.source_path, &temporary.path, &mut |event| {
            let next = match event {
                CopyEvent::Opened { source, destination } => (|| {
                    let copying = failed(Stage::Copying, &plan.destination);
                    temporary.identity = Some(win32::identity(&destination).map_err(&copying)?);
                    if win32::identity(&source).map_err(&copying)? != plan.source_identity {
                        return Err(copying(differs("the source was replaced".into())));
                    }
                    step(request, Step::TemporaryCreated, Stage::Copying, plan)
                })(),
                CopyEvent::Bytes(done) => {
                    (request.progress)(Progress::Copying { done, total });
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
                *temporary = Temporary::beside(&plan.destination);
                continue;
            }
            Err(e) => Err(failed(Stage::Copying, &plan.destination)(e)),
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
    fn hold(&mut self, request: &Request) -> Result<&File, Outcome> {
        // An antivirus or an indexer may be looking at a file that has just appeared.
        let mut attempts = 0;
        let file = loop {
            match self.open() {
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

    fn open(&self) -> io::Result<File> {
        let file = File::options()
            .access_mode(GENERIC_READ | DELETE | FILE_WRITE_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)?;
        if Some(win32::identity(&file)?) != self.identity {
            return Err(differs("the temporary file was replaced by another program".into()));
        }
        Ok(file)
    }

    /// Deletes it if it is there and it is ours. Tells about it only if it had to stay.
    fn discard(mut self) -> Option<Leftover> {
        self.identity?;
        let file = match self.file.take().map_or_else(|| self.open(), Ok) {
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

/// Reads the whole file. `None` if it was cancelled.
fn hash(
    mut file: &File,
    cancel: &AtomicBool,
    read: &mut dyn FnMut(u64),
) -> io::Result<Option<Hash>> {
    file.rewind()?;
    let mut hasher = Hasher::new();
    let mut block = vec![0; BLOCK];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match file.read(&mut block) {
            Ok(0) => return Ok(Some(hasher.finalize())),
            Ok(bytes) => {
                hasher.update(&block[..bytes]);
                read(bytes as u64);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Announces a step, and stops if the listener or the person says so.
fn step(request: &Request, step: Step, stage: Stage, plan: &Plan) -> Result<(), Outcome> {
    request
        .checkpoint
        .reached(step, &plan.destination)
        .map_err(failed(stage, &plan.destination))?;
    go_on(request)
}

fn go_on(request: &Request) -> Result<(), Outcome> {
    if request.cancel.load(Ordering::Relaxed) { Err(Outcome::Cancelled) } else { Ok(()) }
}

fn failed(stage: Stage, path: &Path) -> impl Fn(io::Error) -> Outcome {
    move |error| Outcome::Failed { stage, path: path.to_owned(), error }
}

fn rejected(path: &Path, reason: Rejection) -> Outcome {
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
