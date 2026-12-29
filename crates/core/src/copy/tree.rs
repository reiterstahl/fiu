//! Copies a folder with everything in it.
//!
//! One thread walks the source, creates the folders and puts files in a queue with little room. A
//! fixed group of workers copies them, one file each. Memory depends on how deep the tree is and on
//! the size of the queue, not on how many files there are.
//!
//! Every folder stays open, without permission to rename or delete it, until its last file is done.
//! Nobody can replace it with a link that leads somewhere else in the meantime.

use super::file::{self, copy_located, copy_one, failed, final_name};
use super::report::{MAX_PROBLEMS, Problem, Rejection, Report, Side, Stage, Summary, Trouble};
use super::{Leftover, Outcome, Request, Verify};
use crate::volume::{self, is_present, real_path};
use crate::win32::{self, Identity};
use std::ffi::OsString;
use std::fs::{self, File, Metadata, ReadDir};
use std::io::{self, ErrorKind};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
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
    let record = Record {
        request,
        summary: Mutex::default(),
        drives: OnceLock::new(),
        lost: AtomicBool::new(false),
        destination: OnceLock::new(),
    };
    // Links count as what they are, not as what they point to.
    if fs::symlink_metadata(request.source).is_ok_and(|found| found.is_dir()) {
        match locate(request) {
            Ok(root) => {
                record.drives(&root.source_path, &root.destination_path);
                if let Ok(identity) = win32::identity(&root.destination) {
                    let _ = record.destination.set(identity);
                }
                if !root.is_new {
                    record.sweep(&root.destination_path);
                }
                copy_tree(request, root, &record);
            }
            Err(Outcome::Rejected { path, reason }) => {
                record.lock().rejected = Some((record.shown(&path), reason));
            }
            Err(outcome) => record.file(Report { outcome, leftover: None }),
        }
    } else {
        if let Ok(found) = fs::metadata(request.source) {
            request.progress.found(found.len());
        }
        request.progress.all_found();
        let report = match file::locate(request) {
            Ok((source, destination)) => {
                record.drives(&source, &destination);
                if let Some(folder) = destination.parent() {
                    record.sweep(folder);
                }
                copy_located(request, &source, &destination)
            }
            Err(outcome) => Report { outcome, leftover: None },
        };
        match report {
            Report { outcome: Outcome::Rejected { path, reason }, .. } => {
                record.lock().rejected = Some((record.shown(&path), reason));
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
    let source_path = real_path(&wanted).map_err(&at_source)?;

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
        match real_path(base) {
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
    if created && let Some(journal) = request.journal {
        journal.folder(Path::new(""));
    }
    fs::create_dir_all(&destination_path).map_err(&at_destination)?;
    let destination = win32::open_folder(&destination_path)
        .and_then(|folder| if is_link(&folder.metadata()?) { Err(link()) } else { Ok(folder) })
        .map_err(&at_destination)?;
    // The root of a drive is hidden and belongs to the system. An ordinary folder should not be.
    let ours = created || request.resumed().is_some_and(|j| j.knows_folder(Path::new("")));
    let dress = (ours && source_path.file_name().is_some()).then_some(metadata);
    Ok(Folder {
        source_path,
        destination_path,
        relative: PathBuf::new(),
        _source: source,
        destination,
        is_new: created,
        dress,
        touched: AtomicBool::new(created || request.resumed().is_some()),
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
    /// What comes after the roots.
    relative: PathBuf,
    _source: File,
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
        if !record.is_over() {
            let source = folder.source_path.join(&name);
            let destination = folder.destination_path.join(&name);
            let report = copy_one(
                request,
                &source,
                &destination,
                &folder.relative.join(&name),
                !folder.is_new,
            );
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
        if record.is_over() {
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
                let path = record.shown(&path);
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
    let relative = parent.relative.join(name);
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
    // Written down before, or an abrupt end right after creating it would leave it with the wrong
    // dates forever.
    if let Some(journal) = record.request.journal
        && fs::symlink_metadata(&destination_path).is_err_and(|e| e.kind() == ErrorKind::NotFound)
    {
        journal.folder(&relative);
    }
    // Through the network there may be no way to know beforehand that the destination is in here.
    if win32::identity(&source).is_ok_and(|it| Some(&it) == record.destination.get()) {
        record.unsuitable(source_path, Rejection::Overlap);
        return None;
    }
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
    if !is_new {
        record.sweep(&destination_path);
    }
    let resumed = record.request.resumed();
    let ours = is_new || resumed.is_some_and(|journal| journal.knows_folder(&relative));
    Some(Folder {
        source_path: source_path.to_owned(),
        destination_path,
        relative,
        _source: source,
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
            && let Err(error) = win32::flush_folder(destination)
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
    /// The start of the real paths of the source and the destination, and how a person knows them.
    drives: OnceLock<[(PathBuf, PathBuf); 2]>,
    lost: AtomicBool,
    /// The folder where everything goes.
    destination: OnceLock<Identity>,
}

impl Record<'_> {
    fn lock(&self) -> MutexGuard<'_, Summary> {
        self.summary.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// From here on, a problem may mean that one of the drives went away.
    fn drives(&self, source: &Path, destination: &Path) {
        let _ = self.drives.set([source, destination].map(|path| {
            let root = volume::root(path);
            (root.to_owned(), volume::friendly(root))
        }));
    }

    /// Notices that a drive is gone, instead of blaming every file that was left.
    fn is_lost(&self) -> bool {
        if self.lost.load(Ordering::Relaxed) {
            return true;
        }
        let Some([source, destination]) = self.drives.get() else { return false };
        let side = match (is_present(&source.0), is_present(&destination.0)) {
            (true, true) => return false,
            (_, false) => Side::Destination,
            (false, true) => Side::Source,
        };
        self.lock().lost = Some(side);
        self.lost.store(true, Ordering::Relaxed);
        true
    }

    /// Whether there is no point in starting another file.
    fn is_over(&self) -> bool {
        if self.request.cancelled() {
            self.lock().cancelled = true;
            return true;
        }
        self.lost.load(Ordering::Relaxed)
    }

    /// The path as the person knows it. The names were taken when both drives were there.
    fn shown(&self, path: &Path) -> PathBuf {
        for (real, known) in self.drives.get().into_iter().flatten() {
            if let Ok(rest) = path.strip_prefix(real) {
                return if rest.as_os_str().is_empty() { known.clone() } else { known.join(rest) };
            }
        }
        volume::friendly(path)
    }

    /// Cleans what an abrupt end left in a folder of the destination.
    fn sweep(&self, folder: &Path) {
        if let Some(journal) = self.request.resumed() {
            for left in file::sweep(folder, journal) {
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

    fn file(&self, report: Report) {
        match report.outcome {
            Outcome::Published { bytes, compared } => {
                let mut summary = self.lock();
                summary.published += 1;
                summary.compared += u64::from(compared);
                summary.bytes += bytes;
            }
            Outcome::Confirmed { bytes } => {
                self.request.progress.confirmed(bytes);
                self.lock().confirmed += 1;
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

    fn failed(&self, path: &Path, stage: Stage, error: io::Error) {
        if self.is_lost() {
            return;
        }
        self.lock().worth_retrying = true;
        self.error(path, Trouble::Failed { stage, error });
    }

    fn unsuitable(&self, path: &Path, reason: Rejection) {
        let trouble = Trouble::Unsuitable(reason);
        match reason {
            Rejection::DestinationIsFolder
            | Rejection::DestinationIsFile
            | Rejection::DestinationIsLink => self.conflict(path, trouble),
            _ => self.error(path, trouble),
        }
    }

    fn conflict(&self, path: &Path, trouble: Trouble) {
        self.request.progress.conflict();
        let path = self.shown(path);
        let mut summary = self.lock();
        summary.conflicts += 1;
        keep(&mut summary, path, trouble);
    }

    fn error(&self, path: &Path, trouble: Trouble) {
        self.request.progress.error();
        let path = self.shown(path);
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
