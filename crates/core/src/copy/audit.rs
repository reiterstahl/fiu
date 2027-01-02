//! Makes the list of sums of a folder, and checks a folder against one.
//!
//! Nothing here touches the files that it looks at. It only reads them, from the drive and not from
//! what Windows has in memory. In the [`Request`], the source is the folder and the destination is
//! the list.
//!
//! To check a folder, first it looks at what is there, and then it finds each line of the list among
//! that. No path that comes from a list is ever opened.

use super::file::{
    BIG, BLOCK, OnDrop, Pages, blocks, is_present, is_taken, patiently, random, read_ahead,
};
use super::patience::{self, ask};
use super::report::MAX_PROBLEMS;
use super::tree::{Entries, is_link, is_system};
use super::{Doing, Naming, Progress, Request, Side, TEMPORARY_PREFIX};
use crate::list::{self, List, Sum};
use crate::volume::{self, real_path};
use crate::{cloud, win32};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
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

/// The sums of what a copy leaves at the destination, as it arrives.
#[derive(Default)]
pub struct Sums(Mutex<Vec<(PathBuf, Option<Sum>)>>);

impl Sums {
    /// `relative` is where it was in the source, and at the destination its name may be another one.
    /// Without a sum, it has to be read later.
    pub(super) fn add(&self, relative: &Path, destination: &Path, sum: Option<Sum>) {
        let path = relative.with_file_name(destination.file_name().unwrap_or_default());
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push((path, sum));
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
    /// The first [`MAX_PROBLEMS`] files and folders that are there and that the list does not name, as
    /// long as they are where everything that it names is. A list of one folder has nothing to say of
    /// the others around it.
    pub extra: Vec<Extra>,
    pub extras: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Extra {
    pub path: PathBuf,
    /// It is here only if it has something in it.
    pub is_folder: bool,
}

/// What a list says before looking at any of its files.
#[derive(Debug, PartialEq, Eq)]
pub struct Peek {
    pub files: u64,
    /// The folder, or the file, that it is about. Empty if it is the whole folder.
    pub inside: PathBuf,
    /// Whether the folder has something that the list names.
    pub is_there: bool,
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
    let (folder, name) = list_place(request, &source)?;
    ask(request, Side::Source, move || match free_or(&folder, &name, |_| false)? {
        Ok(path) | Err(path) => Ok(path),
    })
    .map_err(|error| about(request.source, error.kind(), error))
}

/// The folder and the name of the list of something, without looking at whether it is taken.
fn list_place(request: &Request, path: &Path) -> io::Result<(PathBuf, OsString)> {
    let name = list_name(path.file_name().unwrap_or("sums".as_ref()));
    let its = path.to_owned();
    let is_folder = ask(request, Side::Source, move || Ok(fs::metadata(its)?.is_dir()))
        .map_err(|error| about(request.source, error.kind(), error))?;
    let folder = path.parent().filter(|_| !is_folder).unwrap_or(path);
    Ok((folder.to_owned(), name))
}

fn list_name(of: &OsStr) -> OsString {
    let mut name = of.to_owned();
    name.push(".");
    name.push(EXTENSION);
    name
}

/// The first path with that name, or with a number, that is free. `Ok` instead if before that there is
/// one that will do.
fn free_or(
    folder: &Path,
    name: &OsStr,
    will_do: impl Fn(&Path) -> bool,
) -> io::Result<Result<PathBuf, PathBuf>> {
    for name in std::iter::once(name.to_owned()).chain(Naming::default().names(name)) {
        let path = folder.join(name);
        match fs::symlink_metadata(&path) {
            Ok(found) if found.is_file() && will_do(&path) => return Ok(Ok(path)),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Err(path)),
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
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
    let sums = read_all(request, &root, &files, &mut findings, |_, _| None, &|_| ());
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

/// Why a copy has no list.
#[derive(Debug)]
pub(crate) enum Unlisted {
    /// The drive went away. What was just copied to it is in doubt.
    Lost,
    /// The drive does not answer to anything.
    Silent,
    Failed(io::Error),
}

/// Writes the list of what a copy left at the destination of `copied`. What has no sum yet is read now
/// from there. It also tells how many files have a name that cannot be written in a list.
///
/// It is all or nothing: if something cannot be read, there is no list. `None` if nothing arrived, or
/// if somebody stopped it.
///
/// It has the name of the folder that receives the copy. If only some things were chosen, and they are
/// all inside of one, or it is only one, it has the name of that one.
pub(crate) fn list_copy(copied: &Request, sums: Sums) -> Result<(Option<PathBuf>, u64), Unlisted> {
    copied.progress.listing(true);
    let _over = OnDrop(|| copied.progress.listing(false));
    // What is read here was already counted as arrived.
    let progress = Progress::default();
    let request = &Request {
        jobs: copied.jobs,
        journal: copied.journal,
        ..Request::new(copied.destination, copied.destination, copied.control, &progress)
    };
    write_copied(request, copied.progress, sums, copied.only.is_some()).map_err(|error| {
        if progress.is_dead(Side::Source) || progress.is_dead(Side::Destination) {
            return Unlisted::Silent;
        }
        // Everything was there a moment ago.
        let root = progress.root(Side::Destination);
        if root.is_none_or(|root| !is_present(request, &root)) {
            return Unlisted::Lost;
        }
        Unlisted::Failed(error)
    })
}

/// `all` is where whoever looks at the copy is looking.
fn write_copied(
    request: &Request,
    all: &Progress,
    sums: Sums,
    is_chosen: bool,
) -> io::Result<(Option<PathBuf>, u64)> {
    let progress = request.progress;
    let destination = real(request, Side::Source, request.source)?;
    let (root, mut name) = list_place(request, &destination)?;
    progress.drives(&root, &root);

    let mut files = sums.0.into_inner().unwrap_or_else(PoisonError::into_inner);
    // One that was copied again has its newest sum at the end.
    files.reverse();
    files.sort_by(|one, other| one.0.cmp(&other.0));
    files.dedup_by(|one, other| one.0 == other.0);
    let before = files.len();
    files.retain(|(path, _)| list::line(path, &[0; 32]).is_some());
    let unlisted = (before - files.len()) as u64;
    let inside = list::common(files.iter().map(|(path, _)| &**path));
    if let Some(one) = inside.iter().next().filter(|_| is_chosen) {
        name = list_name(one);
    }

    let found: Vec<_> = files
        .iter()
        .filter(|(_, sum)| sum.is_none())
        .map(|(path, _)| Found { relative: path.clone(), size: 0, is_away: false })
        .collect();
    let mut findings = Findings::default();
    let unread: Vec<_> = found.iter().collect();
    let heard = |bytes| all.listed(bytes);
    let read = read_all(request, &root, &unread, &mut findings, |_, _| None, &heard);
    if findings.cancelled {
        return Ok((None, unlisted));
    }
    if findings.lost {
        return Err(ErrorKind::NotConnected.into());
    }
    if let Some((path, wrong)) = findings.problems.first() {
        return Err(about(path, ErrorKind::Other, wrong));
    }
    let mut read = read.into_iter();
    let mut text = String::new();
    for (path, sum) in &files {
        let sum = sum.or_else(|| read.next().flatten());
        let line = sum.and_then(|sum| list::line(path, &sum));
        text.push_str(&line.ok_or_else(|| about(path, ErrorKind::Other, "it has no sum"))?);
    }
    if text.is_empty() {
        return Ok((None, unlisted));
    }

    // If the power went out right after writing it, it is there already.
    let (folder, own) = (root.clone(), text.clone());
    let there = ask(request, Side::Destination, move || {
        let is_same = |path: &Path| {
            fs::metadata(path).is_ok_and(|found| found.len() == own.len() as u64)
                && fs::read(path).is_ok_and(|there| there == own.as_bytes())
        };
        free_or(&folder, &name, is_same)
    })?;
    let path = match there {
        Ok(path) => path,
        Err(path) => Draft::create(request, &root, &path)?.publish(request, text)?,
    };
    Ok((Some(volume::friendly(&path)), unlisted))
}

/// Looks at what a list is about, without reading any file. It does not go further than the names that
/// are directly in the folder.
pub fn peek(request: &Request) -> io::Result<Peek> {
    let list = read_list(request, &real(request, Side::Destination, request.destination)?)?;
    let root = real(request, Side::Source, request.source)?;
    let first = |path: &Path| path.iter().next().map(|name| key(Path::new(name)));
    let named: HashSet<_> = list.entries.iter().filter_map(|entry| first(&entry.path)).collect();
    let mut there = Entries::all(request, &root)?.map_while(Result::ok);
    let is_there = there.any(|(name, _)| named.contains(&key(Path::new(&name))));
    Ok(Peek {
        files: list.entries.len() as u64,
        inside: subject(&list, request.destination),
        is_there,
    })
}

/// What a list is about, out of the folder where it is checked. One with a single file is about that
/// file only if it has its name.
fn subject(list: &List, path: &Path) -> PathBuf {
    let mut inside = list.inside();
    if list.entries.len() == 1 && inside.file_name().map(list_name).as_deref() != path.file_name() {
        inside.pop();
    }
    inside
}

fn read_list(request: &Request, path: &Path) -> io::Result<List> {
    let its = path.to_owned();
    let content = ask(request, Side::Destination, move || {
        if fs::metadata(&its)?.len() > BIGGEST_LIST {
            return Err(ErrorKind::FileTooLarge.into());
        }
        fs::read(its)
    })
    .map_err(|error| about(request.destination, error.kind(), error))?;
    let list = List::read(&content);
    if list.entries.is_empty() {
        return Err(about(
            request.destination,
            ErrorKind::InvalidData,
            "it is not a list of SHA-256 sums",
        ));
    }
    Ok(list)
}

/// Reads every file that the list names, and says which are not as they were.
pub fn check(request: &Request) -> io::Result<Checked> {
    let root = real(request, Side::Source, request.source)?;
    let path = real(request, Side::Destination, request.destination)?;
    request.progress.drives(&root, &path);
    let list = read_list(request, &path)?;
    let inside = key(&subject(&list, request.destination));
    let List { entries, strange } = list;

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

    let as_extra = |is_folder| move |path: PathBuf| Extra { path, is_folder };
    let mut extra: Vec<_> = there.others.into_iter().map(as_extra(true)).collect();
    let unlooked = there.blocked.iter().map(|(path, _)| path);
    let unlooked = unlooked.filter(|path| !named.contains(&key(path))).cloned();
    extra.extend(unlooked.map(as_extra(false)));
    let itself = path.strip_prefix(&root).ok();
    let unnamed = there.files.iter().zip(&is_named).filter(|&(_, is_named)| !is_named);
    extra.extend(unnamed.map(|(file, _)| file.relative.clone()).map(as_extra(false)));
    extra.retain(|it| Some(&*it.path) != itself && Path::new(&key(&it.path)).starts_with(&inside));
    extra.sort();
    let extras = extra.len() as u64;
    extra.truncate(MAX_PROBLEMS);

    let judge = |place, sum: &Sum| (sum != expected[place]).then_some(Wrong::Changed);
    read_all(request, &root, &files, &mut findings, judge, &|_| ());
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
/// comes back has the sum of each one, unless it could not be read. `heard` is told of every block.
fn read_all(
    request: &Request,
    root: &Path,
    files: &[&Found],
    findings: &mut Findings,
    judge: impl Fn(usize, &Sum) -> Option<Wrong> + Sync,
    heard: &(dyn Fn(u64) + Sync),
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
            let result = read(request, &root.join(&file.relative), file, heard);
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
fn read(
    request: &Request,
    path: &Path,
    found: &Found,
    heard: &dyn Fn(u64),
) -> io::Result<Option<Sum>> {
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
        heard(bytes as u64);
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
    /// The date of its folder, if it has to stay as it was: a copy already left it as the original.
    before: Option<u64>,
}

impl Draft {
    fn create(request: &Request, folder: &Path, path: &Path) -> io::Result<Self> {
        let (folder, path) = (folder.to_owned(), path.to_owned());
        // If it is left behind, whoever picks up that copy recognises it and deletes it.
        let own = match request.journal {
            Some(journal) => journal.temporary(journal.next_temporary()),
            None => format!("{TEMPORARY_PREFIX}{:016x}.tmp", random()),
        };
        let keeps_date = request.journal.is_some();
        ask(request, Side::Destination, move || {
            if fs::symlink_metadata(&path).is_ok() {
                return Err(io::Error::from_raw_os_error(ERROR_FILE_EXISTS as i32));
            }
            let date = || Ok::<_, io::Error>(fs::metadata(&folder)?.last_write_time());
            let before = if keeps_date { date().ok() } else { None };
            let file = File::options()
                .access_mode(GENERIC_WRITE | DELETE | FILE_WRITE_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ)
                .create_new(true)
                .write(true)
                .open(folder.join(own))?;
            Ok(Self { file, path, before })
        })
    }

    /// If somebody took its name in the meantime, it gets another one: reading everything again only
    /// for that makes no sense.
    fn publish(self, request: &Request, text: String) -> io::Result<PathBuf> {
        let bytes = text.len() as u64;
        patience::ask_for(request, Side::Destination, bytes, move || {
            let Self { mut file, path, before } = self;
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
            if let Some(folder) = path.parent().map(win32::open_folder) {
                let folder = folder?;
                if before.is_some() {
                    let _ = win32::dress(&folder, None, before, None);
                }
                win32::flush_folder(&folder)?;
            }
            let path = named?;
            volume::settle(&path)?;
            Ok(path)
        })
    }

    fn discard(self, request: &Request) {
        let _ = ask(request, Side::Destination, move || win32::delete(&self.file));
    }
}
