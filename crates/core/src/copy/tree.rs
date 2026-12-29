//! Copies a folder with everything in it.
//!
//! One thread walks the source, creates the folders and puts files in a queue with little room. A
//! fixed group of workers copies them, one file each. Memory depends on how deep the tree is and on
//! the size of the queue, not on how many files there are.
//!
//! Every folder stays open, without permission to rename or delete it, until its last file is done.
//! Nobody can replace it with a link that leads somewhere else in the meantime.

use super::file::{copy_file, copy_one, failed, final_name};
use super::report::{MAX_PROBLEMS, Problem, Rejection, Report, Stage, Summary, Trouble};
use super::{Outcome, Request, Verify};
use crate::win32::{self, Identity};
use std::ffi::OsString;
use std::fs::{self, File, Metadata, ReadDir};
use std::io::{self, ErrorKind};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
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
    let record = Record { request, summary: Mutex::default() };
    // Links count as what they are, not as what they point to.
    if fs::symlink_metadata(request.source).is_ok_and(|found| found.is_dir()) {
        match locate(request) {
            Ok(root) => copy_tree(request, root, &record),
            Err(Outcome::Rejected { path, reason }) => {
                record.lock().rejected = Some((path, reason));
            }
            Err(outcome) => record.file(Report { outcome, leftover: None }),
        }
    } else {
        if let Ok(found) = fs::metadata(request.source) {
            request.progress.found(found.len());
        }
        request.progress.all_found();
        match copy_file(request) {
            Report { outcome: Outcome::Rejected { path, reason }, .. } => {
                record.lock().rejected = Some((path, reason));
            }
            report => record.file(report),
        }
    }
    record.summary.into_inner().unwrap_or_else(PoisonError::into_inner)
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
    let source = open_source(&wanted).map_err(&at_source)?;
    let metadata = source.metadata().map_err(&at_source)?;
    if is_link(&metadata) {
        return Err(reject(&wanted, Rejection::SourceIsLink));
    }
    let source_identity = win32::identity(&source).map_err(&at_source)?;
    let source_path = fs::canonicalize(&wanted).map_err(&at_source)?;

    let wanted = full(request.destination)?;
    // A root such as `E:\` has no name to check.
    let wanted = if wanted.file_name().is_some() {
        final_name(&wanted.components().collect::<PathBuf>())?
    } else {
        wanted
    };
    let at_destination = failed(Stage::CheckingDestination, &wanted);
    // What exists of the destination, by its real path, and what has to be created.
    let mut base = wanted.as_path();
    let mut missing = Vec::new();
    let base = loop {
        match fs::canonicalize(base) {
            Ok(real) => break real,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let (Some(folder), Some(name)) = (base.parent(), base.file_name()) else {
                    return Err(at_destination(e));
                };
                missing.push(name);
                base = folder;
            }
            Err(e) => return Err(at_destination(e)),
        }
    };
    if !fs::metadata(&base).map_err(&at_destination)?.is_dir() {
        return Err(reject(&base, Rejection::DestinationIsFile));
    }
    if is_inside(&base, source_identity).map_err(&at_destination)? {
        return Err(reject(&wanted, Rejection::Overlap));
    }
    if missing.is_empty() {
        let identity = identity_of(&base).map_err(&at_destination)?;
        if is_inside(&source_path, identity).map_err(&at_source)? {
            return Err(reject(&wanted, Rejection::Overlap));
        }
    }
    let created = !missing.is_empty();
    let mut destination_path = base;
    destination_path.extend(missing.iter().rev());
    fs::create_dir_all(&destination_path).map_err(&at_destination)?;
    let destination = win32::open_folder(&destination_path)
        .and_then(|folder| if is_link(&folder.metadata()?) { Err(link()) } else { Ok(folder) })
        .map_err(&at_destination)?;
    // The root of a drive is hidden and belongs to the system. An ordinary folder should not be.
    let dress = (created && source_path.file_name().is_some()).then_some(metadata);
    Ok(Folder {
        source_path,
        destination_path,
        _source: source,
        destination,
        is_new: created,
        dress,
        touched: AtomicBool::new(created),
        parent: None,
    })
}

fn link() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "somebody replaced the folder with a link")
}

/// A folder on both sides, held in place until the last reference goes away.
struct Folder {
    source_path: PathBuf,
    destination_path: PathBuf,
    _source: File,
    destination: File,
    /// We created it, so nothing else should be in it.
    is_new: bool,
    /// Whose dates and attributes it gets once it is full. Folders that were there keep theirs.
    dress: Option<Metadata>,
    /// Something new has its name in it.
    touched: AtomicBool,
    parent: Option<Arc<Folder>>,
}

struct Job {
    folder: Arc<Folder>,
    name: OsString,
}

fn copy_tree(request: &Request, root: Folder, record: &Record) {
    let (sender, receiver) = sync_channel(QUEUE);
    // Only the workers keep the receiver. If they all died, sending would fail instead of waiting
    // forever.
    let receiver = Arc::new(Mutex::new(receiver));
    thread::scope(|scope| {
        for _ in 0..request.jobs.max(1) {
            let receiver = Arc::clone(&receiver);
            scope.spawn(move || work(request, &receiver, record));
        }
        drop(receiver);
        walk(request, root, &sender, record);
        drop(sender);
    });
}

fn work(request: &Request, jobs: &Mutex<Receiver<Job>>, record: &Record) {
    loop {
        let job = jobs.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(Job { folder, name }) = job else { return };
        // After cancelling, the queue still has to be emptied: the walker may be waiting for room.
        if request.cancelled() {
            record.lock().cancelled = true;
        } else {
            let source = folder.source_path.join(&name);
            let destination = folder.destination_path.join(&name);
            let report = copy_one(request, &source, &destination, !folder.is_new);
            if matches!(report.outcome, Outcome::Published { .. }) {
                folder.touched.store(true, Ordering::Relaxed);
            }
            record.file(report);
        }
        finish(folder, record);
    }
}

/// Goes through the source, one folder open per level.
fn walk(request: &Request, root: Folder, jobs: &SyncSender<Job>, record: &Record) {
    let mut open: Vec<(Arc<Folder>, ReadDir)> = Vec::new();
    let enter = |folder: Folder, open: &mut Vec<_>| {
        let folder = Arc::new(folder);
        match fs::read_dir(&folder.source_path) {
            Ok(entries) => open.push((folder, entries)),
            Err(error) => {
                record.failed(&folder.source_path, Stage::Listing, error);
                finish(folder, record);
            }
        }
    };
    enter(root, &mut open);
    while let Some((folder, entries)) = open.last_mut() {
        if request.cancelled() {
            record.lock().cancelled = true;
            break;
        }
        let entry = match entries.next() {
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
        let name = entry.file_name();
        let path = folder.source_path.join(&name);
        let found = match entry.metadata() {
            Ok(found) => found,
            Err(error) => {
                record.failed(&path, Stage::Listing, error);
                continue;
            }
        };
        if is_link(&found) {
            record.unsuitable(&path, Rejection::SourceIsLink);
        } else if found.is_dir() {
            let at_drive_root = folder.source_path.parent().is_none();
            if at_drive_root && SYSTEM_FOLDERS.iter().any(|own| name.eq_ignore_ascii_case(own)) {
                record.lock().left_out.push(path);
                continue;
            }
            let folder = Arc::clone(folder);
            if let Some(child) = create(&folder, &path, &name, record) {
                enter(child, &mut open);
            }
        } else {
            request.progress.found(found.len());
            // It only fails if every worker died, and then the panic is on its way.
            if jobs.send(Job { folder: Arc::clone(folder), name }).is_err() {
                break;
            }
        }
    }
    // Deepest first, so that each one can let go of its parent.
    while let Some((folder, _)) = open.pop() {
        finish(folder, record);
    }
    request.progress.all_found();
}

/// Opens a folder of the source and its pair in the destination, which it creates if needed.
fn create(
    parent: &Arc<Folder>,
    source_path: &Path,
    name: &OsString,
    record: &Record,
) -> Option<Folder> {
    let destination_path = parent.destination_path.join(name);
    let source = open_source(source_path).and_then(|folder| Ok((folder.metadata()?, folder)));
    let (metadata, source) = match source {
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
    let is_new = match fs::create_dir(&destination_path) {
        Ok(()) => {
            parent.touched.store(true, Ordering::Relaxed);
            true
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
        Err(error) => {
            record.failed(&destination_path, Stage::CheckingDestination, error);
            return None;
        }
    };
    let destination =
        win32::open_folder(&destination_path).and_then(|folder| Ok((folder.metadata()?, folder)));
    let destination = match destination {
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
    Some(Folder {
        source_path: source_path.to_owned(),
        destination_path,
        _source: source,
        destination,
        is_new,
        dress: is_new.then_some(metadata),
        touched: AtomicBool::new(false),
        parent: Some(Arc::clone(parent)),
    })
}

/// Lets go of a folder. The last one to do it sets its dates, which until then change with every
/// file, sends the new names to the drive, and then lets go of the folder above.
fn finish(folder: Arc<Folder>, record: &Record) {
    let mut next = Some(folder);
    while let Some(folder) = next.and_then(Arc::into_inner) {
        let destination = &folder.destination;
        if let Some(like) = &folder.dress {
            let (created, written) = (Some(like.creation_time()), Some(like.last_write_time()));
            let attributes = Some(win32::plain_attributes(like));
            if let Err(error) = win32::dress(destination, created, written, attributes) {
                record.failed(&folder.destination_path, Stage::FinishingFolder, error);
            }
        }
        // One time per folder is enough: what each file holds is already on the drive.
        if record.request.verify == Verify::Blake3
            && folder.touched.load(Ordering::Relaxed)
            && let Err(error) = destination.sync_all()
        {
            record.failed(&folder.destination_path, Stage::Flushing, error);
        }
        next = folder.parent;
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

fn is_link(metadata: &Metadata) -> bool {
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
struct Record<'a> {
    request: &'a Request<'a>,
    summary: Mutex<Summary>,
}

impl Record<'_> {
    fn lock(&self) -> MutexGuard<'_, Summary> {
        self.summary.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self, report: Report) {
        match report.outcome {
            Outcome::Published { bytes, compared } => {
                let mut summary = self.lock();
                summary.published += 1;
                summary.compared += u64::from(compared);
                summary.bytes += bytes;
            }
            Outcome::Conflict { path } => self.conflict(path, Trouble::Exists),
            Outcome::Cancelled => self.lock().cancelled = true,
            Outcome::Rejected { path, reason } => self.unsuitable(&path, reason),
            Outcome::Failed { stage, path, error } => self.failed(&path, stage, error),
        }
        if let Some(left) = report.leftover {
            self.error(left.path, Trouble::Leftover(left.error));
        }
    }

    fn failed(&self, path: &Path, stage: Stage, error: io::Error) {
        self.error(path.to_owned(), Trouble::Failed { stage, error });
    }

    fn unsuitable(&self, path: &Path, reason: Rejection) {
        let trouble = Trouble::Unsuitable(reason);
        match reason {
            Rejection::DestinationIsFolder
            | Rejection::DestinationIsFile
            | Rejection::DestinationIsLink => self.conflict(path.to_owned(), trouble),
            _ => self.error(path.to_owned(), trouble),
        }
    }

    fn conflict(&self, path: PathBuf, trouble: Trouble) {
        self.request.progress.conflict();
        let mut summary = self.lock();
        summary.conflicts += 1;
        keep(&mut summary, path, trouble);
    }

    fn error(&self, path: PathBuf, trouble: Trouble) {
        self.request.progress.error();
        let mut summary = self.lock();
        summary.errors += 1;
        keep(&mut summary, path, trouble);
    }
}

fn keep(summary: &mut Summary, path: PathBuf, trouble: Trouble) {
    if summary.problems.len() < MAX_PROBLEMS {
        summary.problems.push(Problem { path, trouble });
    }
}
