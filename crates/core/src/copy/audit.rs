//! Makes the list of sums of a folder, and checks a folder against one.
//!
//! Nothing here touches the files that it looks at. It only reads them, from the drive and not from
//! what Windows has in memory. In the [`Request`], the source is the folder and the destination is
//! the list.
//!
//! To check a folder, first it looks at what is there, and then it finds each line of the list among
//! that. No path that comes from a list is ever opened.

use super::file::{BIG, BLOCK, Pages, blocks, is_present, is_taken, patiently, random, read_ahead};
use super::patience::{self, ask};
use super::report::MAX_PROBLEMS;
use super::tree::{Entries, is_link, is_system};
use super::{Doing, Naming, Request, Side, TEMPORARY_PREFIX};
use crate::list::{self, List, Sum};
use crate::volume::{self, real_path};
use crate::{cloud, win32};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::{fmt, thread};
use windows_sys::Win32::Foundation::{ERROR_FILE_EXISTS, GENERIC_WRITE};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    FILE_WRITE_ATTRIBUTES,
};

/// How the name of a list ends.
pub const EXTENSION: &str = "sha256";

/// The biggest list that is read. It is enough for several million files, and it keeps a film that was
/// taken for a list out of the memory.
const BIGGEST_LIST: u64 = 1 << 30;

/// What is wrong with one file.
#[derive(Clone, Debug)]
pub enum Wrong {
    /// It is not what the list says.
    Changed,
    Missing,
    /// It is a link, or it is behind one, and they are not followed.
    Link,
    /// Its name cannot be written in a list.
    Name,
    Unread(Arc<io::Error>),
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Changed => f.write_str("it is not the same file"),
            Self::Missing => f.write_str("it is not there"),
            Self::Link => f.write_str("it is a link, and they are not followed"),
            Self::Name => f.write_str("its name cannot be written in a list"),
            Self::Unread(error) => write!(f, "it could not be read: {error}"),
        }
    }
}

/// How it went, file by file.
#[derive(Debug, Default)]
pub struct Findings {
    /// Files that were read whole. When checking, those that are as the list says.
    pub good: u64,
    pub bytes: u64,
    pub changed: u64,
    pub missing: u64,
    /// Files that nobody can say anything about.
    pub unknown: u64,
    /// The first [`MAX_PROBLEMS`], from the folder.
    pub problems: Vec<(PathBuf, Wrong)>,
    /// Somebody stopped it before the end.
    pub cancelled: bool,
    /// The drive went away, or it does not answer to anything.
    pub lost: bool,
}

impl Findings {
    /// It got to the end, whatever it found.
    pub fn is_finished(&self) -> bool {
        !self.cancelled && !self.lost
    }

    pub fn is_fine(&self) -> bool {
        self.is_finished() && self.changed + self.missing + self.unknown == 0
    }

    fn wrong(&mut self, path: &Path, wrong: Wrong) {
        *match wrong {
            Wrong::Changed => &mut self.changed,
            Wrong::Missing => &mut self.missing,
            _ => &mut self.unknown,
        } += 1;
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push((path.to_owned(), wrong));
        }
    }
}

#[derive(Debug)]
pub struct Made {
    pub findings: Findings,
    /// Where the list is. `None` if it stopped before the end, or there was nothing to put in it.
    pub list: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Checked {
    pub findings: Findings,
    /// The lines of the list that could not be understood, or that lead out of the folder.
    pub strange: Vec<usize>,
    /// The first [`MAX_PROBLEMS`] files and folders that are there and that the list does not name. A
    /// folder is here only if it has something in it.
    pub extra: Vec<PathBuf>,
    pub extras: u64,
}

impl Checked {
    pub fn is_fine(&self) -> bool {
        self.findings.is_fine() && self.strange.is_empty()
    }
}

/// Where the list of a file or folder goes if nobody says otherwise: inside the folder, or next to the
/// file. The name is a free one.
pub fn usual_list(request: &Request) -> io::Result<PathBuf> {
    let source = std::path::absolute(request.source)?;
    let mut name = source.file_name().map_or_else(|| "sums".into(), OsString::from);
    name.push(".");
    name.push(EXTENSION);
    ask(request, Side::Source, move || {
        let folder = match source.parent() {
            Some(parent) if !fs::metadata(&source)?.is_dir() => parent,
            _ => &source,
        };
        for name in std::iter::once(name.clone()).chain(Naming::default().names(&name)) {
            let path = folder.join(name);
            match fs::symlink_metadata(&path) {
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(path),
                Err(e) => return Err(e),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    })
    .map_err(|error| about(request.source, error.kind(), error))
}

/// Reads a file, or a folder with everything in it, and writes its list. What cannot be read is left
/// out of it, and is told.
pub fn make(request: &Request) -> io::Result<Made> {
    let (root, only) = {
        let source = real(request, Side::Source, request.source)?;
        let its = source.clone();
        let is_folder = ask(request, Side::Source, move || Ok(fs::metadata(its)?.is_dir()))?;
        match (source.parent(), source.file_name()) {
            (Some(folder), Some(name)) if !is_folder => {
                (folder.to_owned(), Some([name.to_owned()]))
            }
            _ => (source, None),
        }
    };
    let list = std::path::absolute(request.destination)?;
    let (Some(folder), Some(name)) = (list.parent(), list.file_name()) else {
        return Err(about(&list, ErrorKind::InvalidInput, "it is not a file name"));
    };
    let folder = real(request, Side::Destination, folder)?;
    request.progress.drives(&root, &folder);

    let mut findings = Findings::default();
    let mut there = look(request, &root, only.as_ref().map(<[_; 1]>::as_slice), None);
    if is_over(request, &root, &mut findings) {
        return Ok(Made { findings, list: None });
    }
    for (path, wrong) in there.blocked.drain(..) {
        findings.wrong(&path, wrong);
    }
    there.files.retain(|file| {
        let has_line = list::line(&file.relative, &[0; 32]).is_some();
        if !has_line {
            findings.wrong(&file.relative, Wrong::Name);
        }
        has_line
    });
    there.files.sort_by(|one, other| one.relative.cmp(&other.relative));
    for file in &there.files {
        request.progress.found(file.size);
    }
    request.progress.all_found();
    if there.files.is_empty() && findings.is_fine() {
        return Err(about(request.source, ErrorKind::NotFound, "there are no files in it"));
    }

    // If it cannot be written there, it is better to know it now than after reading everything.
    let draft = Draft::create(request, &folder, &folder.join(name))
        .map_err(|error| about(&list, error.kind(), error))?;
    let files: Vec<_> = there.files.iter().collect();
    let sums = read_all(request, &root, &files, &mut findings, |_, _| None);
    if !findings.is_finished() || sums.iter().all(Option::is_none) {
        draft.discard(request);
        return Ok(Made { findings, list: None });
    }
    let text = files.iter().zip(&sums).filter_map(|(file, sum)| {
        let sum = sum.as_ref()?;
        list::line(&file.relative, sum)
    });
    let list = draft
        .publish(request, text.collect::<String>())
        .map_err(|error| about(&list, error.kind(), error))?;
    Ok(Made { findings, list: Some(volume::friendly(&list)) })
}

/// Reads every file that the list names, and says which are not as they were.
pub fn check(request: &Request) -> io::Result<Checked> {
    let root = real(request, Side::Source, request.source)?;
    let path = real(request, Side::Destination, request.destination)?;
    request.progress.drives(&root, &path);
    let its = path.clone();
    let content = ask(request, Side::Destination, move || {
        if fs::metadata(&its)?.len() > BIGGEST_LIST {
            return Err(ErrorKind::FileTooLarge.into());
        }
        fs::read(its)
    })
    .map_err(|error| about(request.destination, error.kind(), error))?;
    let List { entries, strange } = List::read(&content);
    drop(content);
    if entries.is_empty() {
        return Err(about(
            request.destination,
            ErrorKind::InvalidData,
            "it is not a list of SHA-256 sums",
        ));
    }

    let mut named = HashSet::new();
    for entry in &entries {
        for path in entry.path.ancestors() {
            if !named.insert(key(path)) {
                break;
            }
        }
    }
    let there = look(request, &root, None, Some(&named));
    let mut findings = Findings::default();
    if is_over(request, &root, &mut findings) {
        return Ok(Checked { findings, strange, extra: Vec::new(), extras: 0 });
    }
    let mut places: HashMap<String, Vec<usize>> = HashMap::new();
    for (place, file) in there.files.iter().enumerate() {
        places.entry(key(&file.relative)).or_default().push(place);
    }
    let blocked: HashMap<_, _> =
        there.blocked.iter().map(|(path, wrong)| (key(path), wrong)).collect();

    let (mut files, mut expected) = (Vec::new(), Vec::new());
    let mut is_named = vec![false; there.files.len()];
    for entry in &entries {
        // Windows does not tell capital letters apart, except in the folders where it was asked to.
        let same = places.get(&key(&entry.path)).map_or(&[][..], Vec::as_slice);
        let exact = same.iter().find(|&&place| there.files[place].relative == entry.path);
        match (exact, same) {
            (Some(&place), _) | (None, &[place]) => {
                is_named[place] = true;
                request.progress.found(there.files[place].size);
                files.push(&there.files[place]);
                expected.push(&entry.sum);
            }
            _ => {
                let why = entry.path.ancestors().find_map(|path| blocked.get(&key(path)));
                findings.wrong(&entry.path, why.map_or(Wrong::Missing, |&why| why.clone()));
            }
        }
    }
    request.progress.all_found();

    let mut extra = there.others;
    let unlooked = there.blocked.iter().map(|(path, _)| path);
    extra.extend(unlooked.filter(|path| !named.contains(&key(path))).cloned());
    let itself = path.strip_prefix(&root).ok();
    let unnamed = there.files.iter().zip(&is_named).filter(|&(_, is_named)| !is_named);
    extra.extend(unnamed.map(|(file, _)| file.relative.clone()));
    extra.retain(|path| Some(&**path) != itself);
    extra.sort();
    let extras = extra.len() as u64;
    extra.truncate(MAX_PROBLEMS);

    read_all(request, &root, &files, &mut findings, |place, sum| {
        (sum != expected[place]).then_some(Wrong::Changed)
    });
    Ok(Checked { findings, strange, extra, extras })
}

fn real(request: &Request, side: Side, path: &Path) -> io::Result<PathBuf> {
    let full = std::path::absolute(path)?;
    ask(request, side, move || real_path(&full)).map_err(|error| about(path, error.kind(), error))
}

/// An error that says what it is about.
fn about(path: &Path, kind: ErrorKind, what: impl fmt::Display) -> io::Error {
    io::Error::new(kind, format!("{}: {what}", path.display()))
}

/// Whether what was seen of a folder may be only a part of it, because somebody stopped it or the drive
/// is not there anymore.
fn is_over(request: &Request, root: &Path, findings: &mut Findings) -> bool {
    findings.cancelled = request.cancelled();
    findings.lost = is_gone(request, root);
    !findings.is_finished()
}

fn is_gone(request: &Request, root: &Path) -> bool {
    request.progress.is_dead(Side::Source) || !is_present(request, volume::root(root))
}

/// The same for two names that are one for Windows.
fn key(path: &Path) -> String {
    path.to_string_lossy().to_uppercase()
}

struct Found {
    relative: PathBuf,
    size: u64,
    /// It is only in the cloud.
    is_away: bool,
}

/// What is in a folder.
#[derive(Default)]
struct There {
    files: Vec<Found>,
    /// What is a link, or could not be looked into.
    blocked: Vec<(PathBuf, Wrong)>,
    /// Folders where nobody had to go, and that have something in them.
    others: Vec<PathBuf>,
}

/// With `folders`, it only goes into those.
fn look(
    request: &Request,
    root: &Path,
    only: Option<&[OsString]>,
    folders: Option<&HashSet<String>>,
) -> There {
    let mut there = There::default();
    let mut pending = vec![PathBuf::new()];
    while let Some(folder) = pending.pop() {
        let path = root.join(&folder);
        let entries = match only {
            Some(only) => Ok(Entries::chosen(request, &path, only)),
            None => Entries::all(request, &path),
        };
        let unread = |error| Wrong::Unread(Arc::new(error));
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) => {
                there.blocked.push((folder, unread(error)));
                continue;
            }
        };
        for entry in entries {
            if request.cancelled() {
                return there;
            }
            let (name, found) = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    there.blocked.push((folder, unread(error)));
                    break;
                }
            };
            let relative = folder.join(&name);
            match found {
                Err(error) => there.blocked.push((relative, unread(error))),
                Ok(found) if is_link(&found) => {
                    there.blocked.push((relative, Wrong::Link));
                }
                Ok(found) if found.is_dir() => {
                    if is_system(&path, &name) {
                        continue;
                    }
                    if folders.is_none_or(|folders| folders.contains(&key(&relative))) {
                        pending.push(relative);
                    } else if has_something(request, &path.join(&name)) {
                        there.others.push(relative);
                    }
                }
                Ok(found) => there.files.push(Found {
                    relative,
                    size: found.len(),
                    is_away: cloud::is_away(&found),
                }),
            }
        }
    }
    there
}

/// Whether there is anything in a folder besides other empty ones. If it cannot be known, there is.
fn has_something(request: &Request, folder: &Path) -> bool {
    let mut pending = vec![folder.to_owned()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = Entries::all(request, &folder) else { return true };
        for entry in entries {
            match entry {
                Ok((name, Ok(found))) if found.is_dir() && !is_link(&found) => {
                    pending.push(folder.join(name));
                }
                _ => return true,
            }
        }
    }
    false
}

/// Reads them all, several at once. `judge` says if there is something wrong with what was read. What
/// comes back has the sum of each one, unless it could not be read.
fn read_all(
    request: &Request,
    root: &Path,
    files: &[&Found],
    findings: &mut Findings,
    judge: impl Fn(usize, &Sum) -> Option<Wrong> + Sync,
) -> Vec<Option<Sum>> {
    let sums = Mutex::new((vec![None; files.len()], findings));
    let lock = || sums.lock().unwrap_or_else(PoisonError::into_inner);
    let next = AtomicUsize::new(0);
    let is_lost = AtomicBool::new(false);
    let work = || {
        loop {
            if is_lost.load(Ordering::Relaxed) {
                return;
            }
            if request.cancelled() {
                lock().1.cancelled = true;
                return;
            }
            let place = next.fetch_add(1, Ordering::Relaxed);
            let Some(file) = files.get(place) else { return };
            let result = read(request, &root.join(&file.relative), file);
            let (sums, findings) = &mut *lock();
            match result {
                Ok(Some(sum)) => {
                    match judge(place, &sum) {
                        Some(wrong) => findings.wrong(&file.relative, wrong),
                        None => {
                            (findings.good, findings.bytes) =
                                (findings.good + 1, findings.bytes + file.size)
                        }
                    }
                    sums[place] = Some(sum);
                }
                Ok(None) => findings.cancelled = true,
                Err(error) if patience::is_stopped(&error) => findings.cancelled = true,
                // The rest are not to blame for it, and neither is this one.
                Err(_) if is_gone(request, root) => {
                    findings.lost = true;
                    is_lost.store(true, Ordering::Relaxed);
                }
                Err(error) => findings.wrong(&file.relative, Wrong::Unread(Arc::new(error))),
            }
        }
    };
    thread::scope(|scope| {
        for _ in 0..request.jobs.max(1) {
            scope.spawn(work);
        }
    });
    sums.into_inner().unwrap_or_else(PoisonError::into_inner).0
}

/// The sum of a file. `None` if somebody stopped it.
fn read(request: &Request, path: &Path, found: &Found) -> io::Result<Option<Sum>> {
    let progress = request.progress;
    progress.started(path);
    if found.is_away {
        let _follow = progress.follow(path, Some(&found.relative), found.size, Doing::Downloading);
        if !cloud::bring(path, &|| !request.cancelled(), &|_| ())? {
            return Ok(None);
        }
    }
    let its = path.to_owned();
    let (file, size) = ask(request, Side::Source, move || {
        // Nobody can write in it in the meantime.
        let file = patiently(|| {
            File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_NO_BUFFERING)
                .open(&its)
        })?;
        let size = file.metadata()?.len();
        Ok((Arc::new(file), size))
    })?;
    let mut follow = progress.follow(path, Some(&found.relative), size, Doing::Checking);
    let mut hasher = Sha256::new();
    let mut place = 0;
    let mut add = |pages: &mut Pages, bytes: usize| {
        hasher.update(&pages.bytes()[..bytes]);
        place += bytes as u64;
        follow.compared(bytes as u64);
        !request.cancelled()
    };
    if size >= BIG {
        read_ahead(
            request,
            &file,
            0,
            size,
            |error| error,
            |_, pages, bytes| Ok(add(pages, bytes)),
        )?;
    } else {
        let mut read = blocks(request, Side::Source, &file, size);
        let mut pages = Pages::new(size.min(BLOCK as u64) as usize);
        let mut place = 0;
        while place < size {
            let (mut full, bytes) = read(pages, place)?;
            if !add(&mut full, bytes) {
                break;
            }
            place += bytes as u64;
            pages = full;
        }
    }
    patience::let_go(request, file);
    if place < size {
        return Ok(None);
    }
    follow.publish();
    Ok(Some(hasher.finalize().into()))
}

/// A list that does not have its name yet.
struct Draft {
    file: File,
    /// Where it will be.
    path: PathBuf,
}

impl Draft {
    fn create(request: &Request, folder: &Path, path: &Path) -> io::Result<Self> {
        let (folder, path) = (folder.to_owned(), path.to_owned());
        ask(request, Side::Destination, move || {
            if fs::symlink_metadata(&path).is_ok() {
                return Err(io::Error::from_raw_os_error(ERROR_FILE_EXISTS as i32));
            }
            let own = folder.join(format!("{TEMPORARY_PREFIX}{:016x}.tmp", random()));
            let file = File::options()
                .access_mode(GENERIC_WRITE | DELETE | FILE_WRITE_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ)
                .create_new(true)
                .write(true)
                .open(own)?;
            Ok(Self { file, path })
        })
    }

    /// If somebody took its name in the meantime, it gets another one: reading everything again only
    /// for that makes no sense.
    fn publish(self, request: &Request, text: String) -> io::Result<PathBuf> {
        let bytes = text.len() as u64;
        patience::ask_for(request, Side::Destination, bytes, move || {
            let Self { mut file, path } = self;
            let name = path.file_name().unwrap_or_default().to_owned();
            let written = file.write_all(text.as_bytes()).and_then(|()| file.sync_all());
            let named = written.and_then(|()| {
                for name in std::iter::once(name.clone()).chain(Naming::default().names(&name)) {
                    let path = path.with_file_name(name);
                    match win32::rename_new(&file, &path) {
                        Err(e) if is_taken(&e) => {}
                        result => return result.map(|()| path),
                    }
                }
                Err(ErrorKind::AlreadyExists.into())
            });
            if named.is_err() {
                let _ = win32::delete(&file);
            }
            let path = named?;
            if let Some(folder) = path.parent() {
                win32::flush_folder(&win32::open_folder(folder)?)?;
            }
            volume::settle(&path)?;
            Ok(path)
        })
    }

    fn discard(self, request: &Request) {
        let _ = ask(request, Side::Destination, move || win32::delete(&self.file));
    }
}
