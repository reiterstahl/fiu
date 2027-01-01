//! Disks that do not answer.
//!
//! A worn out disk may insist on one sector for minutes, and Windows insists on top of that. In the
//! meantime nobody can be sure of getting out: not even the function that cancels a read comes
//! back. So whatever may touch a disk is done by a helper, in a thread of its own. If it takes too
//! long it is left behind, and it ends by itself when the disk answers, or when somebody unplugs it.
//!
//! What it means depends on the side. If the source cannot read a file, that file is skipped and
//! the rest goes on. Without the destination there is nothing to go on with, so it gets much more
//! time, and then the whole copy stops and can be picked up later.

use super::{Progress, Request, Side};
use crate::volume;
use crate::win32::{self, CopyEvent, Identity, Next};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fmt, io, thread};

/// How often it looks around while it waits.
const GLANCE: Duration = Duration::from_millis(100);
/// From here on, it is worth telling that the disk does not answer. A slow one that goes on reading or
/// writing is answering, even if it is not our turn yet.
const NOTICE: Duration = Duration::from_secs(4);
/// How often it looks whether the disk is moving, once it takes long.
const BEAT: Duration = Duration::from_millis(500);
/// Somebody wants to stop. A healthy disk ends long before this.
const GRACE: Duration = Duration::from_secs(2);
/// A cheap memory stick may stop to think in the middle of a long write, and there is nothing wrong
/// with it. Nor with the file, if the whole disk of the source goes at a crawl.
const FOR_DESTINATION: u32 = 4;
/// While the disk is still busy with what was left behind, no other file is to blame for it. It is also
/// the most that anything can take, even if the disk never stops working.
const FOR_THE_DISK: u32 = 20;
/// The slowest that a disk can be, in bytes per second, and still be fine.
const SLOWEST: u64 = 1 << 20;
/// What a disk has to move to be taken for busy when it may be the other one that does not answer. The
/// one of the system is never quite still.
const SOMETHING: u64 = 1 << 20;

/// Why nobody waited for the disk anymore.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Left {
    /// It took too long with this. Something else may work.
    Behind,
    /// It does not answer to anything.
    Dead(Side),
    /// Somebody stopped the copy in the meantime.
    Stopped,
}

impl fmt::Display for Left {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Behind => "the drive took too long to answer, and it was left aside",
            Self::Dead(_) => "the drive stopped answering",
            Self::Stopped => "it was stopped",
        })
    }
}

impl std::error::Error for Left {}

impl From<Left> for io::Error {
    fn from(left: Left) -> Self {
        Self::new(io::ErrorKind::TimedOut, left)
    }
}

fn left(error: &io::Error) -> Option<Left> {
    error.get_ref()?.downcast_ref().copied()
}

/// Whether the disk took too long to answer, and that was all.
pub fn is_silent(error: &io::Error) -> bool {
    left(error) == Some(Left::Behind)
}

pub(super) fn is_stopped(error: &io::Error) -> bool {
    left(error) == Some(Left::Stopped)
}

/// The side whose disk does not answer to anything.
pub(super) fn dead(error: &io::Error) -> Option<Side> {
    match left(error)? {
        Left::Dead(side) => Some(side),
        _ => None,
    }
}

/// Whether what was being done may still be going on.
pub(super) fn is_left(error: &io::Error) -> bool {
    left(error).is_some()
}

type Errand = Box<dyn FnOnce() + Send>;

thread_local! {
    /// The helper of this thread, while it comes back.
    static HELPER: RefCell<Option<Sender<Errand>>> = const { RefCell::new(None) };
}

fn helper() -> io::Result<Sender<Errand>> {
    let (sender, errands) = channel::<Errand>();
    thread::Builder::new().spawn(move || errands.into_iter().for_each(|errand| errand()))?;
    Ok(sender)
}

/// Says that something is over when it goes away, however that happens.
struct Over(Arc<AtomicBool>);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn errand(work: impl FnOnce() + Send + 'static) -> (Errand, Arc<AtomicBool>) {
    let is_over = Arc::new(AtomicBool::new(false));
    let over = Over(Arc::clone(&is_over));
    let errand = Box::new(move || {
        let _over = over;
        work();
    });
    (errand, is_over)
}

/// Gives it to the helper. What comes back tells whether it is over.
fn send_off(work: impl FnOnce() + Send + 'static) -> io::Result<Arc<AtomicBool>> {
    let (errand, is_over) = errand(work);
    HELPER.with_borrow_mut(|slot| {
        let errand = match slot {
            Some(helper) => match helper.send(errand) {
                Ok(()) => return Ok(()),
                // It broke in its last errand.
                Err(unsent) => unsent.0,
            },
            None => errand,
        };
        let new = helper()?;
        let _ = new.send(errand);
        *slot = Some(new);
        Ok::<_, io::Error>(())
    })?;
    Ok(is_over)
}

/// Whether the disks that somebody waits for are doing anything, for us or for anybody else. Windows
/// knows, and there is no need to ask them.
struct Pulse {
    roots: Vec<PathBuf>,
    /// Both sides are in the same one.
    is_one: bool,
    /// How much they have to move to count, in bytes.
    least: u64,
    /// What they had moved the last time that it counted, and when that was.
    last: Option<(u64, Instant)>,
    /// It was seen moving, and not only once.
    has_moved: bool,
    /// What they had moved when it began to look, and when that was.
    first: Option<(u64, Instant)>,
    /// The answer that is on its way. Not even this is sure to come back.
    asked: Option<Receiver<Option<u64>>>,
    next: Instant,
    /// They do not have that number, as it happens with the network.
    is_unknown: bool,
}

impl Pulse {
    fn of(progress: &Progress, sides: &[Side]) -> Self {
        let mut roots: Vec<_> = sides.iter().filter_map(|&side| progress.root(side)).collect();
        let is_one = roots.len() == 2 && roots[0] == roots[1];
        roots.dedup();
        let least = if roots.len() > 1 { SOMETHING } else { 1 };
        roots.retain(|root| !volume::is_shared(root));
        let is_unknown = roots.is_empty();
        let next = Instant::now() + BEAT;
        Self {
            roots,
            is_one,
            least,
            last: None,
            has_moved: false,
            first: None,
            asked: None,
            next,
            is_unknown,
        }
    }

    /// Never waits.
    fn look(&mut self) {
        if let Some(answer) = &self.asked {
            match answer.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(Some(moved)) => {
                    self.first.get_or_insert_with(|| (moved, Instant::now()));
                    let more = self.last.map(|(before, _)| moved.wrapping_sub(before));
                    if more.is_none_or(|more| more >= self.least) {
                        self.last = Some((moved, Instant::now()));
                        self.has_moved = more.is_some();
                    }
                }
                Ok(None) | Err(TryRecvError::Disconnected) => self.is_unknown = true,
            }
            self.asked = None;
            self.next = Instant::now() + BEAT;
        }
        if self.is_unknown || Instant::now() < self.next {
            return;
        }
        let (say, heard) = sync_channel(1);
        let roots = self.roots.clone();
        let asked = thread::Builder::new().spawn(move || {
            let moved = roots.iter().filter_map(|root| volume::moved(root).ok());
            let _ = say.send(moved.reduce(u64::wrapping_add));
        });
        match asked {
            Ok(_) => self.asked = Some(heard),
            Err(_) => self.is_unknown = true,
        }
    }

    /// For how long nothing has moved, if that can be known.
    fn still(&self) -> Option<Duration> {
        self.last.filter(|_| !self.is_unknown).map(|(_, since)| since.elapsed())
    }

    /// Whether it is known that nothing has moved for that long.
    fn is_still(&self, time: Duration) -> bool {
        self.still().is_some_and(|still| still > time)
    }

    /// Whether it has just been seen moving.
    fn is_working(&self) -> bool {
        self.has_moved && self.still().is_some_and(|still| still < NOTICE)
    }

    /// Whether it works, but so slowly that anything may have to wait for its turn. If it moves a lot
    /// and something does not come, there is another reason. What is halfway does not count yet, so
    /// there may be some time between one thing and the next.
    fn is_crawling(&self, patience: Duration) -> bool {
        let (Some((first, began)), Some((last, seen))) = (self.first, self.last) else {
            return false;
        };
        let time = seen.duration_since(began).as_millis() as u64;
        let is_working = self.has_moved && !self.is_still(patience);
        is_working && last.wrapping_sub(first) < SLOWEST * time / 1000
    }
}

/// Waits for the helper to say something, for as long as it is reasonable. When it is about to give
/// up on the source, `is_source_fine` may tell that the slow one is the other.
fn hear<T>(
    request: &Request,
    from: &Receiver<T>,
    is_over: &Arc<AtomicBool>,
    mut side: Side,
    more: Duration,
    is_source_fine: Option<&dyn Fn() -> bool>,
) -> io::Result<T> {
    let (progress, patience) = (request.progress, request.control.patience());
    let (mut begun, mut stopping, mut notice) = (Instant::now(), None, None);
    let mut was_busy = false;
    // Windows does not say which of the two is the slow one.
    let sides =
        if is_source_fine.is_some() { &[Side::Source, Side::Destination][..] } else { &[side] };
    let mut pulse = Pulse::of(progress, sides);
    // Nobody could tell if it was the source.
    let mut is_in_doubt = false;
    loop {
        match from.recv_timeout(GLANCE) {
            Ok(said) => return Ok(said),
            Err(RecvTimeoutError::Disconnected) => return Err(broke()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let is_busy = progress.is_busy_with_the_past();
        pulse.look();
        let is_quiet = begun.elapsed() > NOTICE
            && if pulse.is_unknown {
                // Nobody can tell, so it gets the time that it would need to write everything.
                begun.elapsed() > NOTICE + more
            } else {
                !pulse.is_working()
            };
        if !is_busy && !is_quiet {
            notice = None;
        } else if notice.is_none() {
            notice = Some(progress.waits_for_a_disk());
        }
        if was_busy && !is_busy {
            // Now it can begin with this one.
            begun = Instant::now();
        }
        was_busy = is_busy;
        let waited = begun.elapsed();
        let why = if request.is_stopped() {
            // If the destination is working, it is worth letting it end: nothing is left behind.
            // What Windows copies, it deletes by itself.
            let is_hopeless =
                side == Side::Source || is_source_fine.is_some() || pulse.is_still(GRACE);
            let grace = match (is_busy, is_hopeless) {
                // Something else already had its chance, and everybody is leaving.
                (true, _) => GRACE / 4,
                (_, true) => GRACE,
                _ => patience,
            };
            let since: &mut Instant = stopping.get_or_insert_with(Instant::now);
            (since.elapsed() > grace).then_some(Left::Stopped)
        } else if progress.is_dead(side) {
            Some(Left::Dead(side))
        } else if is_busy {
            (waited > patience * FOR_THE_DISK + more).then_some(Left::Dead(side))
        } else if side == Side::Destination {
            // While it works there is hope, although not forever. If it is known to be still, it does
            // not matter how much it had to write.
            let is_still = match pulse.still() {
                Some(still) => still.min(waited) > patience * FOR_DESTINATION,
                None => waited > patience * FOR_DESTINATION + more,
            };
            let is_over = is_still || waited > patience * FOR_THE_DISK + more;
            is_over.then_some(if is_in_doubt { Left::Behind } else { Left::Dead(side) })
        } else {
            // It already showed that it is not asleep.
            let limit = if progress.has_a_past() { patience / 3 } else { patience };
            // There may be nothing wrong with the file.
            let limit = if is_source_fine.is_none() && pulse.is_crawling(patience) {
                limit * FOR_DESTINATION
            } else {
                limit
            };
            // Asking which of the two it is takes time too.
            let limit = is_source_fine.map_or(limit, |_| limit.saturating_sub(glance(request)));
            (waited > limit + more).then_some(Left::Behind)
        };
        if why == Some(Left::Behind)
            && side == Side::Source
            && let Some(ask) = is_source_fine
        {
            // Full of what it still has to write, a drive may take too long to read anything.
            is_in_doubt = pulse.is_one && pulse.is_working();
            if is_in_doubt || ask() {
                side = Side::Destination;
                if !is_in_doubt {
                    pulse = Pulse::of(progress, &[side]);
                }
                continue;
            }
        }
        if let Some(why) = why {
            if let Left::Dead(side) = why {
                progress.dead(side);
            }
            progress.left_behind(Arc::clone(is_over));
            HELPER.with_borrow_mut(|slot| *slot = None);
            return Err(why.into());
        }
    }
}

/// Does something that may touch a disk, and gives up if the disk does not answer.
pub(super) fn ask<T: Send + 'static>(
    request: &Request,
    side: Side,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    ask_for(request, side, 0, work)
}

/// The same, for what may have so many bytes to write before it can answer.
pub(super) fn ask_for<T: Send + 'static>(
    request: &Request,
    side: Side,
    bytes: u64,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (errand, answer) = noting_down(work);
    wait_for(request, side, bytes, errand)?;
    answer().unwrap_or_else(|| Err(broke()))
}

/// Something that leaves its result where the other one finds it. If nobody comes for it, it goes
/// away with whoever did it.
fn noting_down<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> (Errand, impl FnOnce() -> Option<T>) {
    let answer = Arc::new(Mutex::new(None));
    let theirs = Arc::clone(&answer);
    let errand = Box::new(move || {
        let result = work();
        *theirs.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
    });
    (errand, move || answer.lock().unwrap_or_else(PoisonError::into_inner).take())
}

fn broke() -> io::Error {
    io::Error::other("a helper broke")
}

/// Apart from what it gives back, everything that asks does the same.
fn wait_for(request: &Request, side: Side, bytes: u64, work: Errand) -> io::Result<()> {
    if request.progress.is_dead(side) {
        // It may own files of that disk, and closing them has to wait for it as well.
        let _ = thread::Builder::new().spawn(move || drop(work));
        return Err(Left::Dead(side).into());
    }
    let (say, heard) = sync_channel(1);
    let is_over = send_off(move || {
        work();
        let _ = say.send(());
    })?;
    hear(request, &heard, &is_over, side, Duration::from_secs(bytes / SLOWEST), None)
}

/// How long is a moment.
fn glance(request: &Request) -> Duration {
    GRACE.max(request.control.patience() / 5)
}

/// Asks something without waiting for more than a moment, whatever else is going on. `None` if there
/// was no answer.
pub(super) fn at_a_glance<T: Send + 'static>(
    request: &Request,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (work, answer) = noting_down(work);
    let (say, heard) = sync_channel(1);
    let (errand, is_over) = errand(move || {
        work();
        let _ = say.send(());
    });
    thread::Builder::new().spawn(errand).ok()?;
    if heard.recv_timeout(glance(request)) == Err(RecvTimeoutError::Timeout) {
        request.progress.left_behind(is_over);
    }
    answer()
}

/// Closing a file may have to wait for the disk too, if it is still busy with that same file.
pub(super) fn let_go(request: &Request, thing: impl Send + 'static) {
    if request.progress.is_busy_with_the_past() {
        let _ = thread::Builder::new().spawn(move || drop(thing));
    }
}

/// What Windows tells while it copies.
pub(super) enum Event {
    /// Both files are open and nothing has been written yet.
    Opened { source: io::Result<Identity>, destination: io::Result<Identity> },
    /// Bytes copied so far, counting every stream.
    Bytes(u64),
    /// Something went wrong, and the copy is about to end with that error.
    Failed,
}

/// [`win32::copy_new`], but it can be left behind. In that case, Windows deletes what it had written
/// as soon as it comes back.
pub(super) fn copy_new(
    request: &Request,
    from: &Path,
    to: &Path,
    is_source_fine: &dyn Fn() -> bool,
    watch: &mut dyn FnMut(Event) -> Next,
) -> io::Result<()> {
    enum Said {
        Now(Event),
        Ended(io::Result<()>),
    }
    let (say, heard) = sync_channel(1);
    let (answer, answered) = sync_channel(1);
    let (from, to) = (from.to_owned(), to.to_owned());
    let is_over = send_off(move || {
        let result = win32::copy_new(&from, &to, &mut |event| {
            let event = match event {
                CopyEvent::Opened { source, destination } => Event::Opened {
                    source: win32::identity(&source),
                    destination: win32::identity(&destination),
                },
                CopyEvent::Bytes(bytes) => Event::Bytes(bytes),
                CopyEvent::Failed => Event::Failed,
            };
            // If nobody listens anymore, there is no point in going on.
            let is_heard = say.send(Said::Now(event)).is_ok();
            if is_heard { answered.recv().unwrap_or(Next::Cancel) } else { Next::Cancel }
        });
        let _ = say.send(Said::Ended(result));
    })?;
    // This one is busy until the end. Whoever watches may need another.
    let mine = HELPER.take();
    loop {
        let said =
            hear(request, &heard, &is_over, Side::Source, Duration::ZERO, Some(is_source_fine));
        match said? {
            Said::Now(event) => drop(answer.send(watch(event))),
            Said::Ended(result) => {
                HELPER.set(mine);
                return result;
            }
        }
    }
}
