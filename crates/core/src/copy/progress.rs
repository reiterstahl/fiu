//! How the copy is going. Whoever wants to show it looks whenever it likes: the engine never waits
//! for a screen, and nothing piles up if nobody looks.

use super::report::{MAX_PROBLEMS, Problem, Side};
use crate::volume;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How many of the last files are remembered.
const LATEST: usize = 8;
/// Before this, sending a file to the drive is not worth telling.
const WORTH_TELLING: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Progress {
    found_files: AtomicU64,
    found_bytes: AtomicU64,
    all_found: AtomicBool,
    copied_bytes: AtomicU64,
    compared_bytes: AtomicU64,
    published_files: AtomicU64,
    published_bytes: AtomicU64,
    confirmed_files: AtomicU64,
    confirmed_bytes: AtomicU64,
    left_bytes: AtomicU64,
    away_bytes: AtomicU64,
    /// How much of that already came, of the files that are not done yet.
    arrived_bytes: AtomicU64,
    /// Everything that came from the cloud, also of the files that are done.
    downloaded_bytes: AtomicU64,
    /// How many are waiting for a disk that does not answer.
    waiting: AtomicU64,
    behind: Mutex<Vec<Arc<AtomicBool>>>,
    has_a_past: AtomicBool,
    /// By side.
    dead: [AtomicBool; 2],
    /// Where the drives are, by side.
    roots: [OnceLock<PathBuf>; 2],
    kept_bytes: AtomicU64,
    again_files: AtomicU64,
    again_bytes: AtomicU64,
    conflicts: AtomicU64,
    errors: AtomicU64,
    leaving: AtomicBool,
    checked_again: AtomicU64,
    removed_files: AtomicU64,
    listing: AtomicBool,
    listed: AtomicU64,
    files: Mutex<Files>,
    problems: Mutex<Vec<Arc<Problem>>>,
}

#[derive(Default)]
struct Files {
    next: u64,
    current: PathBuf,
    active: Vec<(u64, Active)>,
    latest: VecDeque<Latest>,
    halfway: Vec<Active>,
}

/// A file that is being copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
    /// The real path of the source. Only its name is fit to be shown.
    pub path: PathBuf,
    /// From the root of the copy, when copying a folder.
    pub relative: Option<PathBuf>,
    pub size: u64,
    /// How much of it is at the destination, by this run or an earlier one.
    pub copied: u64,
    /// How much of that was read back and compared.
    pub compared: u64,
    pub doing: Doing,
    /// When it began to do that.
    pub since: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    /// Big files take turns.
    Waiting,
    /// It was only in the cloud.
    Downloading,
    /// Comparing what an earlier run left of it, to go on from there.
    Recovering,
    Copying,
    /// Windows has all of it, and the drive is still writing it down.
    Settling,
    Checking,
    /// Everything arrived, and it is compared once more before its original goes away.
    CheckingAgain,
}

/// A file that has just arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Latest {
    pub path: PathBuf,
    pub size: u64,
    pub at: Instant,
}

/// The numbers at one moment. They are read one by one, so they may be slightly apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub found_files: u64,
    pub found_bytes: u64,
    /// Until this is true, the totals are still growing.
    pub all_found: bool,
    /// Bytes handed to the system, including files that are still halfway.
    pub copied_bytes: u64,
    /// Bytes read back from the drive and compared.
    pub compared_bytes: u64,
    pub published_files: u64,
    pub published_bytes: u64,
    /// Done by an earlier run of the same copy.
    pub confirmed_files: u64,
    pub confirmed_bytes: u64,
    /// Of files that were looked at and will not arrive.
    pub left_bytes: u64,
    /// Of files that still have to be downloaded from the cloud.
    pub away_bytes: u64,
    /// What already came from there.
    pub downloaded_bytes: u64,
    /// Of files that an earlier run left halfway: what did not have to be copied again. Neither
    /// `copied_bytes` nor `compared_bytes` count them.
    pub kept_bytes: u64,
    pub conflicts: u64,
    pub errors: u64,
    /// A disk has not answered for a while, and it is doing nothing else either.
    pub silent: bool,
    /// Every file in course is only waiting for the drive to write down the last of it, and it takes
    /// long enough to be told.
    pub settling: bool,
    /// Everything arrived, and now it takes the originals away.
    pub leaving: bool,
    /// Of originals that were compared with their copy once more, whether they went away or not.
    pub checked_again_bytes: u64,
    pub removed_files: u64,
    /// Everything arrived, and the list of sums is being made.
    pub listing: bool,
    /// What had to be read for it because its sum was not known.
    pub listed_bytes: u64,
    /// The last file that was started, by its real path. Only its name is fit to be shown.
    pub current: PathBuf,
    /// The ones that are in course, from the first to begin to the last.
    pub active: Vec<Active>,
    /// The last ones to arrive, newest first.
    pub latest: Vec<Latest>,
    /// The ones that stay halfway for another time.
    pub halfway: Vec<Active>,
}

impl Snapshot {
    /// What is at the destination and does not have to be copied again, in bytes.
    pub fn safe_bytes(&self) -> u64 {
        self.published_bytes
            + self.confirmed_bytes
            + self.halfway.iter().map(|file| file.copied).sum::<u64>()
    }
}

/// A file that is in the cloud. Once this goes away, it is not waited for anymore.
pub struct Away<'a> {
    progress: &'a Progress,
    size: u64,
    arrived: AtomicU64,
}

impl<'a> Away<'a> {
    /// Its size was already added to what is away.
    pub(super) fn new(progress: &'a Progress, size: u64) -> Self {
        Self { progress, size, arrived: AtomicU64::new(0) }
    }

    /// How much of it came so far. Whoever says it may know less than before.
    pub(super) fn arrived(&self, total: u64) {
        let total = total.min(self.size);
        let before = self.arrived.fetch_max(total, Relaxed);
        let new = total.saturating_sub(before);
        self.progress.arrived_bytes.fetch_add(new, Relaxed);
        self.progress.downloaded_bytes.fetch_add(new, Relaxed);
    }
}

impl Drop for Away<'_> {
    fn drop(&mut self) {
        self.progress.away_bytes.fetch_sub(self.size, Relaxed);
        self.progress.arrived_bytes.fetch_sub(*self.arrived.get_mut(), Relaxed);
    }
}

impl Progress {
    pub fn look(&self) -> Snapshot {
        let files = self.files();
        let (away, arrived) = (self.away_bytes.load(Relaxed), self.arrived_bytes.load(Relaxed));
        Snapshot {
            found_files: self.found_files.load(Relaxed),
            found_bytes: self.found_bytes.load(Relaxed),
            all_found: self.all_found.load(Relaxed),
            copied_bytes: self.copied_bytes.load(Relaxed),
            compared_bytes: self.compared_bytes.load(Relaxed),
            published_files: self.published_files.load(Relaxed),
            published_bytes: self.published_bytes.load(Relaxed),
            confirmed_files: self.confirmed_files.load(Relaxed),
            confirmed_bytes: self.confirmed_bytes.load(Relaxed),
            left_bytes: self.left_bytes.load(Relaxed),
            away_bytes: away.saturating_sub(arrived),
            downloaded_bytes: self.downloaded_bytes.load(Relaxed),
            kept_bytes: self.kept_bytes.load(Relaxed),
            conflicts: self.conflicts.load(Relaxed),
            errors: self.errors.load(Relaxed),
            silent: self.waiting.load(Relaxed) > 0,
            settling: {
                let mut busy = files.active.iter().filter(|(_, it)| it.doing != Doing::Waiting);
                let mut is_any = false;
                busy.all(|(_, it)| {
                    is_any = true;
                    it.doing == Doing::Settling && it.since.elapsed() > WORTH_TELLING
                }) && is_any
            },
            leaving: self.leaving.load(Relaxed),
            checked_again_bytes: self.checked_again.load(Relaxed),
            removed_files: self.removed_files.load(Relaxed),
            listing: self.listing.load(Relaxed),
            listed_bytes: self.listed.load(Relaxed),
            current: files.current.clone(),
            active: files.active.iter().map(|(_, file)| file.clone()).collect(),
            latest: files.latest.iter().cloned().collect(),
            halfway: files.halfway.clone(),
        }
    }

    fn files(&self) -> MutexGuard<'_, Files> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn found(&self, bytes: u64) {
        self.found_files.fetch_add(1, Relaxed);
        self.found_bytes.fetch_add(bytes, Relaxed);
    }

    /// It is not going to be copied after all, and does not count.
    pub(super) fn not_found(&self, bytes: u64) {
        self.found_files.fetch_sub(1, Relaxed);
        self.found_bytes.fetch_sub(bytes, Relaxed);
    }

    /// While what it returns exists, somebody is waiting for a disk that does not answer.
    pub(super) fn waits_for_a_disk(&self) -> Quiet<'_> {
        self.waiting.fetch_add(1, Relaxed);
        Quiet(self)
    }

    /// Something that a disk never finished. What is given tells if it is over at last.
    pub(super) fn left_behind(&self, is_over: Arc<AtomicBool>) {
        self.has_a_past.store(true, Relaxed);
        self.behind().push(is_over);
    }

    /// Whether a disk already failed to answer in time.
    pub(super) fn has_a_past(&self) -> bool {
        self.has_a_past.load(Relaxed)
    }

    /// Whether a disk is still busy with something that was left behind.
    pub(super) fn is_busy_with_the_past(&self) -> bool {
        let mut behind = self.behind();
        behind.retain(|is_over| !is_over.load(SeqCst));
        !behind.is_empty()
    }

    fn behind(&self) -> MutexGuard<'_, Vec<Arc<AtomicBool>>> {
        self.behind.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where both drives are, given a real path in each. Only the first time counts.
    pub(super) fn drives(&self, source: &Path, destination: &Path) {
        for (slot, path) in self.roots.iter().zip([source, destination]) {
            let _ = slot.set(volume::root(path).to_owned());
        }
    }

    pub(super) fn root(&self, side: Side) -> Option<PathBuf> {
        self.roots[side as usize].get().cloned()
    }

    /// The disk on that side does not answer to anything.
    pub(super) fn dead(&self, side: Side) {
        self.dead[side as usize].store(true, Relaxed);
    }

    pub(super) fn is_dead(&self, side: Side) -> bool {
        self.dead[side as usize].load(Relaxed)
    }

    pub(super) fn all_found(&self) {
        self.all_found.store(true, Relaxed);
    }

    pub(super) fn started(&self, file: &Path) {
        file.clone_into(&mut self.files().current);
    }

    fn published(&self, file: Active) {
        self.published_files.fetch_add(1, Relaxed);
        self.published_bytes.fetch_add(file.size, Relaxed);
        let latest = &mut self.files().latest;
        latest.truncate(LATEST - 1);
        latest.push_front(Latest { path: file.path, size: file.size, at: Instant::now() });
    }

    pub(super) fn confirmed(&self, bytes: u64) {
        self.confirmed_files.fetch_add(1, Relaxed);
        self.confirmed_bytes.fetch_add(bytes, Relaxed);
    }

    pub(super) fn left(&self, bytes: u64) {
        self.left_bytes.fetch_add(bytes, Relaxed);
    }

    pub(super) fn away(&self, bytes: u64) {
        self.away_bytes.fetch_add(bytes, Relaxed);
    }

    /// Whether it is worth looking if a file is in the cloud.
    pub(super) fn has_away(&self) -> bool {
        self.away_bytes.load(Relaxed) > 0
    }

    /// An earlier run left this here, but it has to be looked at from the beginning: it is no longer
    /// there, or it was halfway. If it is still good, it will be counted as something new.
    pub(super) fn again(&self, files: u64, bytes: u64) {
        self.again_files.fetch_add(files, Relaxed);
        self.again_bytes.fetch_add(bytes, Relaxed);
    }

    /// How much of what earlier runs did is counted anew, in files and in bytes.
    pub(crate) fn counted_again(&self) -> (u64, u64) {
        (self.again_files.load(Relaxed), self.again_bytes.load(Relaxed))
    }

    pub(super) fn leaving(&self) {
        self.leaving.store(true, Relaxed);
    }

    pub(super) fn listing(&self, is_it: bool) {
        self.listing.store(is_it, Relaxed);
    }

    pub(super) fn listed(&self, bytes: u64) {
        self.listed.fetch_add(bytes, Relaxed);
    }

    /// Follows an original while it is compared with its copy once more.
    pub(super) fn checks_again(
        &self,
        path: &Path,
        relative: Option<&Path>,
        size: u64,
    ) -> Again<'_> {
        // What arrived was already counted, and this one adds nothing to it.
        let follow = self.follow(path, relative, size, Doing::CheckingAgain);
        follow.change(|file| file.copied = size);
        Again { follow, read: AtomicU64::new(0) }
    }

    pub(super) fn removed(&self) {
        self.removed_files.fetch_add(1, Relaxed);
    }

    pub(super) fn conflict(&self) {
        self.conflicts.fetch_add(1, Relaxed);
    }

    /// What went wrong so far. Only the first [`MAX_PROBLEMS`], as in the summary.
    pub fn problems(&self) -> Vec<Arc<Problem>> {
        self.problems.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(super) fn problem(&self, problem: &Arc<Problem>) {
        let mut problems = self.problems.lock().unwrap_or_else(PoisonError::into_inner);
        if problems.len() < MAX_PROBLEMS {
            problems.push(Arc::clone(problem));
        }
    }

    pub(super) fn error(&self) {
        self.errors.fetch_add(1, Relaxed);
    }

    /// Follows one file, and forgets its bytes if it does not get to the end.
    pub(super) fn follow(
        &self,
        path: &Path,
        relative: Option<&Path>,
        size: u64,
        doing: Doing,
    ) -> Follow<'_> {
        let mut files = self.files();
        let id = files.next;
        files.next += 1;
        let (path, relative) = (path.to_owned(), relative.map(Path::to_owned));
        let since = Instant::now();
        let file = Active { path, relative, size, copied: 0, compared: 0, doing, since };
        files.active.push((id, file));
        Follow { progress: self, id, size, copied: 0, compared: 0, kept: 0, end: End::Forgotten }
    }
}

pub(super) struct Quiet<'a>(&'a Progress);

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        self.0.waiting.fetch_sub(1, Relaxed);
    }
}

/// What becomes of a file once nobody follows it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Forgotten,
    Published,
    Halfway,
}

/// An original that is compared with its copy once more. Both are read, one after the other.
pub(super) struct Again<'a> {
    follow: Follow<'a>,
    read: AtomicU64,
}

impl Again<'_> {
    pub fn read(&self, bytes: u64) {
        let before = self.read.fetch_add(bytes, Relaxed);
        let compared = (before + bytes) / 2;
        self.follow.progress.checked_again.fetch_add(compared - before / 2, Relaxed);
        self.follow.change(|file| file.compared = compared);
    }
}

impl Drop for Again<'_> {
    fn drop(&mut self) {
        // Whatever happened with it, it is over.
        let rest = self.follow.size.saturating_sub(*self.read.get_mut() / 2);
        self.follow.progress.checked_again.fetch_add(rest, Relaxed);
    }
}

pub(super) struct Follow<'a> {
    progress: &'a Progress,
    id: u64,
    size: u64,
    /// By this run, and so are the ones compared.
    copied: u64,
    compared: u64,
    kept: u64,
    end: End,
}

impl Follow<'_> {
    fn change(&self, change: impl FnOnce(&mut Active)) {
        let mut files = self.progress.files();
        if let Some((_, file)) = files.active.iter_mut().find(|(id, _)| *id == self.id) {
            change(file);
        }
    }

    pub fn now(&self, doing: Doing) {
        self.change(|file| {
            if file.doing != doing {
                (file.doing, file.since) = (doing, Instant::now());
            }
        });
    }

    /// This much was already there, and it is the same.
    pub fn kept(&mut self, more: u64) {
        self.progress.kept_bytes.fetch_add(more, Relaxed);
        self.kept += more;
        self.change(|file| (file.copied, file.compared) = (self.kept, self.kept));
    }

    /// `total` counts what this run did. The extra streams of a file are not part of its size.
    pub fn copied(&mut self, total: u64) {
        let total = total.min(self.size - self.kept).max(self.copied);
        self.progress.copied_bytes.fetch_add(total - self.copied, Relaxed);
        self.copied = total;
        self.change(|file| file.copied = self.kept + total);
    }

    pub fn compared(&mut self, more: u64) {
        self.progress.compared_bytes.fetch_add(more, Relaxed);
        self.compared += more;
        self.change(|file| file.compared = self.kept + self.compared);
    }

    pub fn publish(&mut self) {
        self.end = End::Published;
    }

    /// It stays there for another time.
    pub fn postpone(&mut self) {
        self.end = End::Halfway;
    }
}

impl Drop for Follow<'_> {
    fn drop(&mut self) {
        let mut files = self.progress.files();
        let Some(place) = files.active.iter().position(|(id, _)| *id == self.id) else { return };
        let (_, file) = files.active.remove(place);
        if self.end == End::Halfway {
            files.halfway.push(file.clone());
        }
        drop(files);
        if self.end == End::Published {
            self.progress.published(file);
        } else {
            self.progress.copied_bytes.fetch_sub(self.copied, Relaxed);
            self.progress.compared_bytes.fetch_sub(self.compared, Relaxed);
            self.progress.kept_bytes.fetch_sub(self.kept, Relaxed);
        }
    }
}
