//! Moves a file or a folder.
//!
//! Inside one drive only the names change, and there is nothing to copy nor to delete.
//!
//! Between two drives it is a copy like any other, always checked, and then a stage of its own that
//! takes the originals away. It does not begin until every file has arrived and is safe in the
//! other drive: if one fails, no original is touched. Then each one is looked at again, together
//! with its copy, both held so that nobody can change them in the meantime. If there is anything
//! odd, the original stays.
//!
//! So, wherever it is cut, there is always at least one whole file.

use super::check;
use super::file::{Seen, failed, is_taken, patiently, rejected};
use super::patience::ask;
use super::tree::{Record, free_name, is_link, is_system, nearest, overlaps};
use super::{
    Clash, Decision, Doing, Outcome, Rejection, Request, Side, Stage, Stay, Summary, Trouble,
};
use crate::checkpoint::Step;
use crate::journal::{Journal, Resolved};
use crate::volume::{self, real_path};
use crate::win32;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, GENERIC_READ};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
};

/// How long an antivirus or an indexer may keep a file that was already deleted.
const PATIENCE: Duration = Duration::from_secs(2);

/// Opens something to delete it or to give it another name. Its content does not matter, so an
/// antivirus has nothing to look at.
fn open(path: &Path, share: u32) -> io::Result<File> {
    patiently(|| {
        File::options()
            .access_mode(DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
            .share_mode(share)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    })
}

/// Keep the main streams closed to writers until the decision to delete is final. The copy only
/// needs read access. A second open of the same file for deletion must fail.
fn for_comparison(path: &Path, access: u32) -> io::Result<Arc<File>> {
    patiently(|| {
        File::options()
            .access_mode(GENERIC_READ | access)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    })
    .map(Arc::new)
}

/// Moves everything by changing its name. `None` if it goes to another drive.
pub(crate) fn rename(request: &Request) -> Option<Summary> {
    let record = Record::new(request, Summary { renamed: true, ..Summary::default() });
    match try_rename(request, &record) {
        Ok(true) => {}
        Ok(false) => return None,
        Err(Outcome::Rejected { path, reason }) => record.reject(&path, reason),
        Err(Outcome::Failed { stage, path, error }) => record.failed(&path, stage, error),
        Err(_) => return None,
    }
    request.progress.all_found();
    Some(record.end())
}

/// Whether it could be done this way.
fn try_rename(request: &Request, record: &Record) -> Result<bool, Outcome> {
    let full =
        |path: &Path| std::path::absolute(path).map_err(|_| rejected(path, Rejection::BadName));
    let source = full(request.source)?;
    let at_source = failed(Stage::OpeningSource, &source);
    // By its real path, except for the last name: if that one is a link, it is not followed.
    let source = match (request.only, source.parent(), source.file_name()) {
        (None, Some(folder), Some(name)) => real_path(folder).map_err(&at_source)?.join(name),
        _ => real_path(&source).map_err(&at_source)?,
    };
    let found = fs::symlink_metadata(&source).map_err(|e| match e.kind() {
        ErrorKind::NotFound => rejected(&source, Rejection::SourceMissing),
        _ => at_source(e),
    })?;
    if is_link(&found) {
        return Err(rejected(&source, Rejection::SourceIsLink));
    }
    let wanted = full(request.destination)?;
    let (base, missing) = nearest(&wanted)?;
    if volume::root(&base) != volume::root(&source)
        || source.parent().is_none() && request.only.is_none()
    {
        return Ok(false);
    }
    let at_destination = failed(Stage::CheckingDestination, &wanted);
    if found.is_dir() && overlaps(request, &source, &base, missing.is_empty())? {
        return Err(rejected(&wanted, Rejection::Overlap));
    }
    record.drives(&source, &base);
    let mut destination = base;
    destination.extend(&missing);
    record.roots(&source, &destination);
    let folder = match request.only {
        Some(_) => Some(destination.as_path()),
        None => destination.parent(),
    };
    if let Some(folder) = folder {
        fs::create_dir_all(folder).map_err(&at_destination)?;
    }
    if let Some(journal) = request.journal {
        // If it is cut, what is not there anymore is already in its place.
        journal.leave();
    }
    if let Some(unwanted) = request.unwanted {
        // It takes an instant, and nobody is going back for anything.
        unwanted.close();
    }
    let shift = Shift { request, record };
    match request.only {
        None => drop(shift.one(&source, &destination, Path::new(""))),
        Some(only) => {
            for name in only {
                shift.one(&source.join(name), &destination.join(name), Path::new(name));
            }
        }
    }
    // The names are what was moved.
    for folder in [folder, source.parent().filter(|_| request.only.is_none())] {
        let _ =
            folder.map(|folder| win32::open_folder(folder).and_then(|it| win32::flush_folder(&it)));
    }
    let _ = volume::settle(&source);
    Ok(true)
}

struct Shift<'a> {
    request: &'a Request<'a>,
    record: &'a Record<'a>,
}

impl Shift<'_> {
    /// Moves one thing, whatever it is. `false` if it, or something inside it, stays.
    fn one(&self, from: &Path, to: &Path, relative: &Path) -> bool {
        let Self { request, record } = self;
        if record.is_over() {
            return false;
        }
        let everybody = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let opened = open(from, everybody).and_then(|file| Ok((file.metadata()?, file)));
        let (found, file) = match opened {
            Ok(opened) => opened,
            // An earlier run did it, and could not get to the end.
            Err(e) if e.kind() == ErrorKind::NotFound && request.resumed().is_some() => {
                return true;
            }
            Err(error) => {
                record.failed(from, Stage::Moving, error);
                return false;
            }
        };
        let size = if found.is_dir() { 0 } else { found.len() };
        if let Some(Resolved::Skipped) = request.resumed().and_then(|it| it.resolved(relative)) {
            request.progress.found(size);
            record.skipped(size);
            return false;
        }
        let is_folder = found.is_dir() && !is_link(&found);
        let is_split =
            is_folder && request.unwanted.is_some_and(|unwanted| unwanted.is_split(relative));
        if request.is_out(relative) && !is_split {
            return false;
        }
        if is_split {
            // A part of it stays, so it cannot go in one piece.
            match fs::create_dir(to) {
                Ok(()) => {
                    let all = self.merge(file, from, to, relative);
                    let dressed = win32::open_folder(to).and_then(|folder| {
                        let (created, written) = (found.creation_time(), found.last_write_time());
                        let attributes = win32::plain_attributes(&found);
                        win32::dress(&folder, Some(created), Some(written), Some(attributes))
                    });
                    if let Err(error) = dressed {
                        record.failed(to, Stage::FinishingFolder, error);
                    }
                    return all;
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => {
                    record.failed(to, Stage::Moving, error);
                    return false;
                }
            }
        }
        // It goes around again only if somebody changes things in the meantime.
        loop {
            let seen = match Seen::at(request, Side::Destination, to) {
                Ok(None) => match win32::rename_new(&file, to) {
                    Ok(()) => {
                        self.arrived(from, to, size);
                        return true;
                    }
                    Err(e) if is_taken(&e) => continue,
                    Err(error) => {
                        record.failed(from, Stage::Moving, error);
                        return false;
                    }
                },
                Ok(Some(seen)) => seen,
                Err(outcome) => {
                    record.outcome(outcome);
                    return false;
                }
            };
            let reason = if win32::identity(&file).is_ok_and(|it| seen.is(it)) {
                Some(Rejection::SameFile)
            } else if seen.is_link() {
                Some(Rejection::DestinationIsLink)
            } else {
                match (is_folder, seen.metadata.is_dir()) {
                    (true, true) => return self.merge(file, from, to, relative),
                    (true, false) => Some(Rejection::DestinationIsFile),
                    (false, true) => Some(Rejection::DestinationIsFolder),
                    (false, false) => None,
                }
            };
            request.progress.found(size);
            if let Some(reason) = reason {
                record.unsuitable(to, reason);
                request.progress.left(size);
                return false;
            }
            let path = record.shown(to);
            let source = record.shown(from);
            let folder = to.parent().unwrap_or(to);
            let name = to.file_name().unwrap_or_default();
            let clash = Clash {
                path: &path,
                source: &source,
                arriving: &found,
                there: &seen.metadata,
                free_name: &|naming| free_name(request, folder, name, naming).ok(),
            };
            let decision = match request.judge {
                Some(judge) => judge.decide(&clash),
                None => {
                    record.conflict(to, Trouble::Exists);
                    request.progress.left(size);
                    return false;
                }
            };
            return match decision {
                None => {
                    record.cancel();
                    false
                }
                Some(Decision::Skip) => {
                    if let Some(journal) = request.journal {
                        journal.skipped(relative);
                    }
                    record.skipped(size);
                    false
                }
                Some(Decision::Replace) => {
                    // Somebody agreed to replace what they saw, not what may be there now.
                    let result = if seen.is_as_it_was(request, to) {
                        win32::rename_over(&file, to)
                    } else {
                        Err(ErrorKind::AlreadyExists.into())
                    };
                    self.settled(result, from, to, size)
                }
                Some(Decision::KeepBoth(naming)) => {
                    // Names are tried without asking first: only one can win.
                    for name in naming.names(name) {
                        let free = to.with_file_name(name);
                        match win32::rename_new(&file, &free) {
                            Err(e) if is_taken(&e) => {}
                            result => return self.settled(result, from, &free, size),
                        }
                    }
                    false
                }
            };
        }
    }

    fn settled(&self, result: io::Result<()>, from: &Path, to: &Path, size: u64) -> bool {
        match result {
            Ok(()) => {
                self.count(from, to, size);
                true
            }
            Err(error) => {
                self.record.failed(from, Stage::Moving, error);
                self.request.progress.left(size);
                false
            }
        }
    }

    fn arrived(&self, from: &Path, to: &Path, size: u64) {
        self.request.progress.found(size);
        self.count(from, to, size);
    }

    fn count(&self, from: &Path, to: &Path, size: u64) {
        let mut follow = self.request.progress.follow(from, None, size, Doing::Copying);
        follow.copied(size);
        follow.compared(size);
        follow.publish();
        drop(follow);
        self.record.renamed(size);
        // It is already there: whatever the listener says, that is what happened.
        let _ = self.request.checkpoint.reached(Step::Published, to);
    }

    /// Both are folders: what is in one goes into the other.
    fn merge(&self, folder: File, from: &Path, to: &Path, relative: &Path) -> bool {
        let names = match names(from) {
            Ok(names) => names,
            Err(error) => {
                self.record.failed(from, Stage::Listing, error);
                return false;
            }
        };
        let mut all = true;
        for name in names {
            all &= self.one(&from.join(&name), &to.join(&name), &relative.join(&name));
        }
        if !all {
            return false;
        }
        match win32::delete(&folder) {
            Ok(()) => true,
            Err(error) => {
                self.record.failed(from, Stage::Removing, error);
                false
            }
        }
    }
}

/// All of them at once: what is about to happen changes the folder.
fn names(folder: &Path) -> io::Result<Vec<OsString>> {
    fs::read_dir(folder)?.map(|entry| Ok(entry?.file_name())).collect()
}

/// Whether there is nothing left to take away. Without its drive, nobody can tell.
pub(crate) fn is_gone(source: &Path) -> bool {
    fs::symlink_metadata(source).is_err_and(|e| e.kind() == ErrorKind::NotFound)
        && volume::is_present(volume::root(source))
}

/// Takes away the originals of a copy that got to its end. The journal has to know every file of
/// it, and not only those of earlier runs.
pub(crate) fn take_away(request: &Request, journal: &Journal, summary: Summary) -> Summary {
    let record = Record::new(request, summary);
    request.progress.leaving();
    let paths = real_path(request.source)
        .map_err(failed(Stage::Removing, request.source))
        .and_then(|source| {
            let destination = real_path(request.destination)
                .map_err(failed(Stage::CheckingDestination, request.destination))?;
            Ok((source, destination))
        });
    match paths {
        Ok((source, destination)) => {
            record.drives(&source, &destination);
            record.roots(&source, &destination);
            match secure(&destination) {
                Ok(()) => {
                    Leave { request, record: &record, journal }.all(&source, &destination);
                    if !record.is_over()
                        && let Err(error) = settle(request, &source)
                    {
                        record.failed(&source, Stage::Removing, error);
                    }
                }
                Err(outcome) => record.outcome(outcome),
            }
        }
        Err(outcome) => record.outcome(outcome),
    }
    record.end()
}

/// The content of every folder of the copy is already in its drive. This is for the ones above,
/// which may have been created for it, up to the root, which is the one that counts on exFAT.
fn secure(destination: &Path) -> Result<(), Outcome> {
    for folder in destination.ancestors().skip(1) {
        match win32::open_folder(folder).and_then(|folder| win32::flush_folder(&folder)) {
            // It was not us who created it, then.
            Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {}
            result => result.map_err(failed(Stage::Flushing, folder))?,
        }
    }
    Ok(())
}

/// Windows deletes in its memory first, and does not say it if the drive goes away before it gets
/// there: what was moved would come back with it, when nobody remembers the move any more.
fn settle(request: &Request, source: &Path) -> io::Result<()> {
    let source = source.to_owned();
    ask(request, Side::Source, move || {
        let is_whole = is_gone(&source);
        // The names of the originals were in it, or its own was in the one above.
        let folder = if is_whole { source.parent() } else { Some(&*source) };
        // It may be that it can be emptied but not written in, and that is not a reason to fail.
        if let Some(Ok(folder)) = folder.map(win32::open_folder) {
            win32::flush_folder(&folder)?;
        }
        volume::settle(&source)
    })
}

struct Leave<'a> {
    request: &'a Request<'a>,
    record: &'a Record<'a>,
    journal: &'a Journal,
}

/// A folder whose content is being taken away.
struct Level {
    from: PathBuf,
    to: PathBuf,
    relative: PathBuf,
    names: std::vec::IntoIter<OsString>,
    /// Whether everything that was in it is gone.
    is_empty: bool,
}

impl Leave<'_> {
    fn all(&self, source: &Path, destination: &Path) {
        let record = self.record;
        if !fs::symlink_metadata(source).is_ok_and(|found| found.is_dir()) {
            if !record.is_over() {
                self.file(source, destination, Path::new(""));
            }
            return;
        }
        let mut open = Vec::new();
        self.enter(source.to_owned(), destination.to_owned(), PathBuf::new(), &mut open);
        while let Some(level) = open.last_mut() {
            if record.is_over() {
                return;
            }
            let Some(name) = level.names.next() else {
                let is_gone = open.pop().is_some_and(|level| self.folder(&level));
                if let Some(above) = open.last_mut() {
                    above.is_empty &= is_gone;
                }
                continue;
            };
            let from = level.from.join(&name);
            let relative = level.relative.join(&name);
            let found = match fs::symlink_metadata(&from) {
                Ok(found) => found,
                Err(e) if e.kind() == ErrorKind::NotFound && !record.is_lost() => continue,
                Err(error) => {
                    level.is_empty = false;
                    record.failed(&from, Stage::Removing, error);
                    continue;
                }
            };
            if is_link(&found) || is_system(&level.from, &name) {
                // The copy already said that it leaves them where they are.
                level.is_empty = false;
                continue;
            }
            if self.request.is_out(&relative) {
                // Even if it had arrived before somebody took it out.
                level.is_empty = false;
                let unwanted = self.request.unwanted;
                if !found.is_dir() || !unwanted.is_some_and(|it| it.is_split(&relative)) {
                    continue;
                }
            }
            if found.is_dir() {
                let to = level.to.join(&name);
                if !self.enter(from, to, relative, &mut open)
                    && let Some(level) = open.last_mut()
                {
                    level.is_empty = false;
                }
            } else {
                let to = match self.journal.resolved(&relative) {
                    Some(Resolved::Skipped) => {
                        level.is_empty = false;
                        continue;
                    }
                    Some(Resolved::Kept(name)) => level.to.join(name),
                    None => level.to.join(&name),
                };
                level.is_empty &= self.file(&from, &to, &relative);
            }
        }
    }

    fn enter(&self, from: PathBuf, to: PathBuf, relative: PathBuf, open: &mut Vec<Level>) -> bool {
        let found = match (self.request.only, open.is_empty()) {
            (Some(only), true) => Ok(only.to_vec()),
            _ => names(&from),
        };
        match found {
            Ok(names) => {
                let names = names.into_iter();
                open.push(Level { from, to, relative, names, is_empty: true });
                true
            }
            Err(error) => {
                self.record.failed(&from, Stage::Removing, error);
                false
            }
        }
    }

    /// Deletes one original if its copy is there and both are as they were. Whether it is gone.
    fn file(&self, from: &Path, to: &Path, relative: &Path) -> bool {
        let record = self.record;
        if let Err(error) = self.request.checkpoint.reached(Step::Leaving, from) {
            record.failed(from, Stage::Removing, error);
            return false;
        }
        // Nobody can delete the copy while we hold it. And if through some other path both were the
        // same file, Windows would not let us open it a second time to delete it.
        let there = match for_comparison(to, 0) {
            Ok(there) => there,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                record.stays(from, Stay::Changed);
                return false;
            }
            Err(error) => {
                record.failed(to, Stage::Removing, error);
                return false;
            }
        };
        let source = for_comparison(from, DELETE | FILE_WRITE_ATTRIBUTES);
        let taken = source.and_then(|original| {
            let (now, copy) = (original.metadata()?, there.metadata()?);
            if win32::identity(original.as_ref())? == win32::identity(there.as_ref())?
                || is_link(&now)
                || is_link(&copy)
                || !self.journal.is_done(relative, &now, &copy)
            {
                return Ok(Err(Stay::Changed));
            }
            // A journal entry can rule out deletion, but dates and lengths cannot authorize it.
            let size = now.len();
            let folder = (!relative.as_os_str().is_empty()).then_some(relative);
            let again = self.request.progress.checks_again(from, folder, size);
            if !check::same(self.request, &original, &there, size, &|bytes| again.read(bytes))? {
                return Ok(Err(Stay::Changed));
            }
            let streams = win32::streams(&original)?;
            if !streams.is_empty() {
                if win32::keeps_streams(&there) {
                    if !check::streams(self.request, from, to, &streams)? {
                        return Ok(Err(Stay::Changed));
                    }
                } else if win32::are_more(&streams) {
                    return Ok(Err(Stay::HasMore));
                }
            }
            if record.is_over() {
                return Ok(Err(Stay::Changed));
            }
            win32::delete(&original).map(Ok)
        });
        match taken {
            Ok(Ok(())) => {
                self.request.progress.removed();
                record.removed();
                // It is already gone: whatever the listener says, that is what happened.
                let _ = self.request.checkpoint.reached(Step::Left, from);
                true
            }
            Ok(Err(why)) => {
                if !record.is_over() {
                    record.stays(from, why);
                }
                false
            }
            Err(error) => {
                record.failed(from, Stage::Removing, error);
                false
            }
        }
    }

    /// Deletes a folder if nothing is left in it. Windows refuses if there is anything.
    fn folder(&self, level: &Level) -> bool {
        let Level { from, to, relative, is_empty, .. } = level;
        let is_whole = self.request.only.is_none() && from.parent().is_some();
        if !is_empty || relative.as_os_str().is_empty() && !is_whole {
            return false;
        }
        if !fs::symlink_metadata(to).is_ok_and(|there| there.is_dir()) {
            self.record.stays(from, Stay::Changed);
            return false;
        }
        let begun = Instant::now();
        loop {
            let result = open(from, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .and_then(|folder| win32::delete(&folder));
            match result {
                Ok(()) => return true,
                // What was just deleted stays until whoever was looking at it lets go.
                Err(e)
                    if e.raw_os_error() == Some(ERROR_DIR_NOT_EMPTY as i32)
                        && begun.elapsed() < PATIENCE =>
                {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => {
                    self.record.failed(from, Stage::Removing, error);
                    return false;
                }
            }
        }
    }
}
