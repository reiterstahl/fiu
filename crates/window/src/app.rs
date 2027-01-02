//! What the window is doing and what each click means. It never talks to Windows about windows: it
//! returns what it needs, and so it can be tested without a screen.

use crate::list::{Keys, List};
use crate::looks::{Looks, Shade};
use crate::pace::{Pace, Reached};
use crate::runner::{
    Again, Audit, Audited, End, Failure, Job, Phase, Question, Route, Running, Sight, Wish,
};
use crate::words;
use fiu_core::control::Control;
use fiu_core::copy::audit::{self, Findings, Peek};
use fiu_core::copy::{Decision, Naming, Progress, Request, Snapshot, Summary};
use fiu_core::operation::{Store, Unfinished};
use fiu_core::volume::{Disks, Place};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use std::{io, mem, thread};

/// How often the numbers change. Faster than this nobody can read them.
const READABLE: Duration = Duration::from_millis(200);
/// How long a copy may take to stop before the window closes anyway.
const PATIENCE: Duration = Duration::from_secs(8);
/// A file from this size on is watched on its own.
const BIG: u64 = 16 << 20;

/// The ones with a number are about that one in the list that is on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Menu,
    Minimize,
    Close,
    ChooseFiles,
    ChooseFolder,
    /// What to do with what arrives: copy it, or move it.
    ToMove(bool),
    Pause,
    GoOn,
    Postpone,
    Stop,
    StopForGood,
    KeepCopying,
    OpenFolder,
    /// Opens or closes what is below.
    Detail,
    /// For a copy that waits: to begin without waiting, or not to begin.
    StartNow,
    LeaveQueue,
    /// One of the files, by its place in the list, and what can be done with it.
    Row(usize),
    Fold(usize),
    TakeOut(usize),
    PutBack(usize),
    TakeOutChosen,
    Search,
    ClearSearch,
    Scroll,
    Skip,
    Replace,
    KeepBoth,
    SameForAll,
    Retry(usize),
    RetryAll,
    CopyList,
    /// The list of copies that are waiting.
    Pending,
    PickUp(usize),
    PickUpAll,
    Forget(usize),
    ForgetForGood,
    KeepPending,
    Shade(Shade),
    Accent(usize),
    /// With a line around the window, or without it.
    Edge(bool),
    LooksReady,
    /// For the list that was offered: to check its files, to take it somewhere else, or nothing.
    CheckOffered,
    CopyOffered,
    LeaveOffered,
    /// Reads the files again, and tells whether they are as their list says.
    Check,
}

/// A button, and the number of the copy that it is about. For the ones that are about the whole
/// window it is 0.
pub type Spot = (u64, Button);

/// What the window has to do for it.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Ask for files, or for a folder, to copy.
    Choose {
        folder: bool,
    },
    /// Ask where to copy those, or where to move them.
    AskDestination {
        files: Vec<PathBuf>,
        moves: bool,
    },
    /// Ask where the files of that list are.
    AskFolderOf(PathBuf),
    Menu,
    Minimize,
    Open(PathBuf),
    CopyText(String),
    /// Remember the colors.
    Wear(Looks),
    /// Everything ended while the person may be looking somewhere else.
    CallAttention,
    Exit,
}

/// A copy that ended with something to say.
pub struct Trouble {
    /// To try again, if there is a point.
    old: Option<Unfinished>,
    failures: Vec<Failure>,
    /// Those that did not fit in the list.
    more: u64,
}

/// What failed, however many copies it comes from.
pub struct Troubles<'a> {
    pub list: Vec<(&'a Failure, Retry)>,
    pub all: u64,
    pub retry_all: Retry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    No,
    Now,
    /// Somebody already asked for it, and it will be when the rest is done.
    AtTheEnd,
}

/// What goes below.
pub enum Panel<'a> {
    Nothing,
    Question(&'a Question),
    Detail,
}

/// What the bar with the buttons asks, instead of offering what it usually does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asking {
    Nothing,
    Stop,
    Close,
    Forget,
}

/// How the last one ended, while there is nothing else to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Whole,
    Unchecked,
    /// So many stayed as they were because the person said so.
    Skipped(u64),
    Stopped,
    Postponed,
    WithTrouble,
}

pub struct Done {
    pub ending: Ending,
    pub route: Route,
    pub last: Snapshot,
    pub verifies: bool,
    pub moves: bool,
    /// It was a move inside one drive.
    pub renamed: bool,
    /// How many things the person took out of it.
    pub taken_out: usize,
    /// Which one it is among the pending ones.
    pub id: Option<u64>,
    /// The list of sums that it left, and how many files could not be in it.
    pub list: Option<(PathBuf, u64)>,
    /// If it was not a copy.
    pub report: Option<Report>,
}

/// How a check ended, or the making of a list.
pub struct Report {
    pub audit: Audit,
    /// Otherwise, why it could not even begin.
    pub found: Result<Audited, String>,
}

impl Done {
    /// What can be checked now.
    pub fn check(&self) -> Option<Audit> {
        match (&self.report, &self.list) {
            (Some(report), _) => Some(report.audit.clone()).filter(Audit::checks),
            (None, Some((list, _))) => Some(Audit::of_list(list)),
            (None, None) => None,
        }
    }
}

/// A list of sums that somebody brought, before knowing what for.
pub struct Offer {
    pub list: PathBuf,
    /// It is to be checked, and nobody has to ask.
    is_chosen: bool,
    hears: Option<Receiver<io::Result<Peek>>>,
    /// `None` until it is known.
    pub peek: Option<Result<Peek, String>>,
}

/// A copy that is waiting for somebody to resume it.
pub struct Pending {
    pub old: Unfinished,
    pub route: Route,
    /// `None` until somebody looks.
    pub is_here: Option<bool>,
}

impl Pending {
    fn new(old: Unfinished) -> Self {
        Self { route: Route::of_order(&old.order), old, is_here: None }
    }
}

/// A copy that is going on, and how it ended until another one takes its place.
pub struct Lane {
    pub id: u64,
    running: Option<(Job, Running)>,
    disks: Later,
    troubles: Vec<Trouble>,
    /// What failed in the one that is running.
    failures: Vec<Failure>,
    /// What to try again when it ends. Nothing inside means everything.
    again: Option<Vec<PathBuf>>,
    pub sight: Option<Sight>,
    /// The files of the one that is running.
    pub list: Option<List>,
    /// The numbers to write, which change less often than the drawing.
    pub numbers: Snapshot,
    numbers_at: Option<Instant>,
    /// How many big files have gone at once, to leave room for them.
    pub bars: usize,
    pub pace: Pace,
    pub done: Option<Done>,
    /// Files that arrived without something that the drive cannot keep, since the last time that the
    /// person began anything.
    pub stripped: u64,
    /// Whether the person wants to see the files.
    pub is_open: bool,
    asking_to_stop: bool,
    pub same_for_all: bool,
}

/// A copy that has not begun.
pub struct Waiting {
    pub id: u64,
    job: Job,
    pub route: Route,
    disks: Later,
    /// The place where it goes on, if it comes from there.
    lane: Option<u64>,
    /// Somebody does not want it to wait.
    is_urgent: bool,
    pub list: List,
    pub is_open: bool,
}

impl Waiting {
    pub fn moves(&self) -> bool {
        self.job.moves()
    }

    pub fn audit(&self) -> Option<&Audit> {
        self.job.audit()
    }
}

/// The disks where a copy goes. Asking may take a while, so another thread does it.
type Later = Arc<OnceLock<Disks>>;

/// Until it is known, it may be the same one.
fn may_be_the_same(one: &Later, other: &Later) -> bool {
    match (one.get(), other.get()) {
        (Some(one), Some(other)) => one.overlap(other),
        _ => true,
    }
}

pub struct App {
    store: Option<Store>,
    pub verify: bool,
    /// Whether each copy leaves a list of sums. Only for what is verified.
    pub sums: bool,
    pub looks: Looks,
    /// Whether the window closes by itself when everything went well.
    pub leaves: bool,
    /// Whether what arrives next is to be moved. It only lasts for one time.
    pub moves: bool,
    /// One for each copy at once. There is always one, even if there is nothing in it.
    pub lanes: Vec<Lane>,
    pub queue: VecDeque<Waiting>,
    /// The last number given to a copy.
    last_id: u64,
    /// The last one that somebody touched: the keyboard is for its list.
    hand: u64,
    /// From the oldest to the newest.
    pub pending: Vec<Pending>,
    /// Which of them have both drives here. Asking may take a while, so another thread does it.
    drives: Option<Receiver<(u64, bool)>>,
    /// The ones that were held when a button was pressed.
    pub keys: Keys,
    pub now: Instant,
    pub is_dressing: bool,
    pub offered: Option<Offer>,
    asking_to_close: bool,
    asking_to_forget: Option<u64>,
    /// How the new one is called when both stay.
    pub naming: Naming,
    /// The button with the mouse over it, or chosen with the keyboard.
    pub over: Option<Spot>,
    /// Since when it waits to close.
    closing: Option<Instant>,
}

impl Lane {
    fn new(id: u64) -> Self {
        Self {
            id,
            running: None,
            disks: Later::default(),
            troubles: Vec::new(),
            failures: Vec::new(),
            again: None,
            sight: None,
            list: None,
            numbers: Snapshot::default(),
            numbers_at: None,
            bars: 1,
            pace: Pace::new(),
            done: None,
            stripped: 0,
            is_open: false,
            asking_to_stop: false,
            same_for_all: false,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    /// Whether something is moving on the screen.
    pub fn is_moving(&self) -> bool {
        self.sight.as_ref().is_some_and(|sight| sight.phase == Phase::Copying && !sight.paused)
    }

    /// Whether the originals go away.
    pub fn is_moving_away(&self) -> bool {
        self.running.as_ref().is_some_and(|(job, _)| job.moves())
    }

    /// What it does, if it is not a copy.
    pub fn audit(&self) -> Option<&Audit> {
        match (&self.running, &self.done) {
            (Some((job, _)), _) => job.audit(),
            (None, Some(done)) => done.report.as_ref().map(|report| &report.audit),
            (None, None) => None,
        }
    }

    /// Whether there is something to see.
    pub fn can_open(&self) -> bool {
        self.sight.is_some() || self.done.is_some()
    }

    fn speaks(&self) -> bool {
        let sight = self.sight.as_ref();
        sight.is_some_and(|it| it.phase == Phase::Waiting || it.question.is_some())
            || self.asking_to_stop
            || !self.troubles.is_empty()
            || self.stripped > 0
            // Whoever asks how the files are wants to read the answer.
            || self.done.is_some() && self.audit().is_some()
    }

    fn went_well(&self) -> bool {
        let well = |done: &Done| {
            matches!(done.ending, Ending::Whole | Ending::Unchecked | Ending::Skipped(_))
        };
        self.done.as_ref().is_some_and(well) && self.troubles().all == 0
    }

    pub fn panel(&self) -> Panel<'_> {
        if let Some(sight) = &self.sight
            && let Some(question) = &sight.question
            && !sight.stopping
        {
            return Panel::Question(question);
        }
        let has_files = self.can_open() && self.audit().is_none();
        if self.is_open && has_files { Panel::Detail } else { Panel::Nothing }
    }

    pub fn troubles(&self) -> Troubles<'_> {
        let mut list = Vec::new();
        let (mut all, mut can_retry) = (0, false);
        for trouble in &self.troubles {
            all += trouble.failures.len() as u64 + trouble.more;
            can_retry |= trouble.old.is_some();
            list.extend(trouble.failures.iter().map(|failure| {
                let can = trouble.old.is_some() && failure.relative.is_some();
                (failure, if can { Retry::Now } else { Retry::No })
            }));
        }
        let mut at_the_end = false;
        if let Some(sight) = &self.sight {
            let more = match &self.running {
                Some((Job::Resume(again), _)) => again.more,
                _ => 0,
            };
            all += self.failures.len() as u64 + more;
            list.extend(self.failures.iter().map(|failure| {
                let retry = match (&failure.relative, &self.again) {
                    _ if !sight.can_wait || sight.stopping => Retry::No,
                    (_, Some(among)) if is_among(failure, among) => Retry::AtTheEnd,
                    (Some(_), _) => Retry::Now,
                    (None, _) => Retry::No,
                };
                can_retry |= retry == Retry::Now;
                at_the_end |= retry == Retry::AtTheEnd;
                (failure, retry)
            }));
        }
        let retry_all = match (can_retry, at_the_end) {
            (true, _) => Retry::Now,
            (false, true) => Retry::AtTheEnd,
            _ => Retry::No,
        };
        Troubles { list, all, retry_all }
    }

    fn begin(&mut self, waiting: Waiting, store: Option<Store>) {
        let Waiting { job, disks, mut list, is_open, .. } = waiting;
        self.is_open = (self.is_open || is_open) && job.audit().is_none();
        if self.is_open {
            list.show();
        }
        let running = Running::start(job.clone(), Arc::clone(&list.unwanted), store);
        self.sight = Some(running.look());
        self.failures = carried(&job).to_vec();
        self.running = Some((job, running));
        self.disks = disks;
        self.list = Some(list);
        self.again = None;
        self.numbers = Snapshot::default();
        self.numbers_at = None;
        self.bars = 1;
        self.pace = Pace::new();
        self.done = None;
        self.same_for_all = false;
    }

    /// Looks at how it goes, and gives its end when it is over.
    fn look(&mut self, at: Instant) -> Option<End> {
        if let Some(list) = &mut self.list {
            list.hear();
        }
        let (job, running) = self.running.as_mut()?;
        let end = running.take_end();
        let sight = running.look();
        if sight.paused || sight.phase != Phase::Copying {
            self.pace.rest();
        } else if job.audit().is_some() {
            let read = sight.now.compared_bytes;
            self.pace.look(at, Reached { copied: read, compared: 0, work: read, place: read });
        } else {
            let (work, _) = work(&sight.now, sight.verifies, job.moves());
            let now = Reached {
                copied: sight.now.copied_bytes,
                compared: sight.now.compared_bytes,
                work,
                place: sight.now.copied_bytes + settled(&sight.now),
            };
            self.pace.look(at, now);
        }
        if let Some(list) = &mut self.list {
            list.all_found = sight.now.all_found;
        }
        if self.numbers_at.is_none_or(|last| at.duration_since(last) >= READABLE) {
            self.numbers = sight.now.clone();
            self.numbers_at = Some(at);
            if let Some(list) = &mut self.list {
                list.count();
            }
        }
        let big = sight.now.active.iter().filter(|file| is_watched(file)).count();
        self.bars = self.bars.max(big.min(2));
        let carried = carried(job);
        if carried.len() + sight.problems.len() != self.failures.len() {
            let new = sight.problems.iter().map(|problem| Failure::from(&**problem));
            self.failures = carried.iter().cloned().chain(new).collect();
        }
        self.sight = Some(sight);
        end
    }

    /// What is left to do after it: something to try again, or something to pick up another day.
    fn ended(&mut self, end: End) -> (Option<Job>, Option<Pending>) {
        let job = self.running.take().map(|(job, _)| job);
        let sight = self.sight.take();
        if let Some(Job::Audit(audit)) = job {
            self.audited(audit, sight.map(|sight| sight.route).unwrap_or_default(), end);
            return (None, None);
        }
        let (route, verifies) =
            sight.map_or_else(Default::default, |sight| (sight.route, sight.verifies));
        let taken_out = self.list.take().map_or(0, |list| list.unwanted.list().len());
        self.asking_to_stop = false;
        self.failures.clear();
        let stopped = end.summary.as_ref().is_some_and(|summary| summary.cancelled)
            || (end.summary.is_none() && end.trouble.is_none());
        let mut failures = job.as_ref().map(carried).unwrap_or_default().to_vec();
        failures.extend(lines(&end, &route));
        let mut more = end.summary.as_ref().map_or(0, untold);
        if let Some(Job::Resume(again)) = &job {
            more += again.more;
        }
        let skipped = end.summary.as_ref().map_or(0, |summary| summary.skipped);
        let ending = match (stopped, failures.is_empty(), verifies) {
            (true, ..) if end.later.is_some() => Ending::Postponed,
            (true, ..) => Ending::Stopped,
            (_, false, _) => Ending::WithTrouble,
            _ if skipped > 0 => Ending::Skipped(skipped),
            (.., true) => Ending::Whole,
            (.., false) => Ending::Unchecked,
        };
        let id = end.later.as_ref().map(|old| old.id);
        self.numbers = end.last.clone();
        let moves = job.as_ref().is_some_and(Job::moves);
        if !moves {
            // When moving, those originals stay, and each one is told about.
            self.stripped += end.summary.as_ref().map_or(0, |summary| summary.stripped);
        }
        let renamed = end.summary.as_ref().is_some_and(|summary| summary.renamed);
        let list = end.summary.as_ref().and_then(|it| Some((it.list.clone()?, it.unlisted)));
        self.done = Some(Done {
            ending,
            route,
            last: end.last,
            verifies,
            moves,
            renamed,
            taken_out,
            id,
            list,
            report: None,
        });
        match (stopped, end.later, self.again.take()) {
            (true, later, _) => return (None, later.map(Pending::new)),
            (false, Some(old), Some(among)) => {
                return (Some(try_again(old, among, failures, more)), None);
            }
            (false, old, _) if !failures.is_empty() => {
                self.troubles.push(Trouble { old, failures, more });
                self.is_open = true;
            }
            _ => {}
        }
        (None, None)
    }

    fn audited(&mut self, audit: Audit, route: Route, end: End) {
        let stopped = || {
            let findings = Findings { cancelled: true, ..Findings::default() };
            Audited { findings, ..Audited::default() }
        };
        let found = end.trouble.map_or_else(|| Ok(end.audited.unwrap_or_else(stopped)), Err);
        let ending = match &found {
            Ok(found) if found.findings.cancelled => Ending::Stopped,
            Ok(found) if found.findings.is_fine() && found.strange == 0 => Ending::Whole,
            _ => Ending::WithTrouble,
        };
        self.list = None;
        self.asking_to_stop = false;
        self.numbers = end.last.clone();
        self.done = Some(Done {
            ending,
            route,
            last: end.last,
            verifies: false,
            moves: false,
            renamed: false,
            taken_out: 0,
            id: None,
            list: None,
            report: Some(Report { audit, found }),
        });
    }

    /// What to do again now, if there is something.
    fn retry(&mut self, index: usize) -> Option<Job> {
        let mut before = 0;
        for place in 0..self.troubles.len() {
            let trouble = &self.troubles[place];
            let end = before + trouble.failures.len();
            if index < end {
                let relative = trouble.failures[index - before].relative.clone();
                if let (Some(relative), Some(_)) = (relative, &trouble.old) {
                    let Trouble { old, failures, more } = self.troubles.remove(place);
                    return old.map(|old| try_again(old, vec![relative], failures, more));
                }
                return None;
            }
            before = end;
        }
        let relative = self.failures.get(index - before).and_then(|it| it.relative.clone());
        match (&mut self.again, relative) {
            // Everything is already in.
            (Some(among), _) if among.is_empty() => {}
            (Some(among), relative) => among.extend(relative),
            (again, Some(relative)) => *again = Some(vec![relative]),
            _ => {}
        }
        None
    }

    fn retry_all(&mut self) -> Vec<Job> {
        if self.is_busy() && !self.failures.is_empty() {
            self.again = Some(Vec::new());
        }
        // What cannot be tried again was already seen.
        let troubles = mem::take(&mut self.troubles).into_iter();
        troubles.filter_map(|trouble| trouble.old).map(Job::from).collect()
    }

    /// Every problem, to paste somewhere else.
    fn problems(&self) -> String {
        let troubles = self.troubles();
        let mut text = String::new();
        let report = self.done.as_ref().and_then(|done| done.report.as_ref());
        if let Some(Ok(found)) = report.map(|report| &report.found) {
            for (path, wrong) in &found.findings.problems {
                text += &format!("{}\t{}\r\n", path.display(), words::trouble::wrong(wrong));
            }
            let told = found.findings.problems.len() as u64 + found.strange;
            if found.wrong() > told {
                text += &format!("{}\r\n", words::and_more(found.wrong() - told));
            }
        }
        for (Failure { path, why, .. }, _) in &troubles.list {
            text += &format!("{path}\t{why}\r\n");
        }
        let more = troubles.all - troubles.list.len() as u64;
        if more > 0 {
            text += &format!("{}\r\n", words::and_more(more));
        }
        text
    }
}

impl App {
    pub fn new(store: Option<Store>, verify: bool, looks: Looks) -> Self {
        let old = store.as_ref().and_then(|store| store.unfinished().ok()).unwrap_or_default();
        let mut app = Self {
            store,
            verify,
            sums: false,
            looks,
            leaves: true,
            moves: false,
            lanes: vec![Lane::new(0)],
            queue: VecDeque::new(),
            last_id: 0,
            hand: 0,
            pending: old.into_iter().map(Pending::new).collect(),
            drives: None,
            keys: Keys::default(),
            now: Instant::now(),
            is_dressing: false,
            offered: None,
            asking_to_close: false,
            asking_to_forget: None,
            naming: Naming::default(),
            over: None,
            closing: None,
        };
        app.look_for_drives();
        app
    }

    pub fn is_busy(&self) -> bool {
        self.lanes.iter().any(Lane::is_busy)
    }

    /// Whether something would be left halfway. Reading some files again is not.
    pub fn is_copying(&self) -> bool {
        self.lanes.iter().any(|lane| lane.is_busy() && lane.audit().is_none())
    }

    /// How many are being copied or checked right now.
    pub fn count(&self) -> usize {
        self.lanes.iter().filter(|lane| lane.is_busy()).count()
    }

    /// Whether it is on its way out, and takes nothing else.
    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    pub fn is_moving(&self) -> bool {
        self.lanes.iter().any(Lane::is_moving)
    }

    /// Whether it is waiting for the answer of the other thread.
    pub fn is_looking(&self) -> bool {
        self.drives.is_some() || self.offered.as_ref().is_some_and(|it| it.hears.is_some())
    }

    /// Whether somebody is reading a folder to show it.
    pub fn is_reading(&self) -> bool {
        self.lists().any(List::is_reading)
    }

    fn lists(&self) -> impl Iterator<Item = &List> {
        let lanes = self.lanes.iter().filter_map(|lane| lane.list.as_ref());
        lanes.chain(self.queue.iter().map(|waiting| &waiting.list))
    }

    /// Whether there is nothing to show about any copy.
    pub fn is_bare(&self) -> bool {
        self.lanes.iter().all(|lane| !lane.can_open())
    }

    /// Whether what is on the screen gets old by itself.
    pub fn has_clock(&self) -> bool {
        self.lanes.iter().any(|lane| lane.is_open) || self.is_bare() && !self.pending.is_empty()
    }

    /// Whether there is something that the person has to see.
    pub fn speaks(&self) -> bool {
        self.asking_to_close
            || self.asking_to_forget.is_some()
            || self.offered.is_some()
            || self.lanes.iter().any(Lane::speaks)
    }

    /// Whether everything ended without any problem, and there is nothing left to do here.
    pub fn is_settled(&self) -> bool {
        !self.is_busy()
            && self.queue.is_empty()
            && self.pending.is_empty()
            && !self.is_dressing
            && !self.speaks()
            && self.lanes.iter().all(Lane::went_well)
    }

    /// What the bar with the buttons of a copy asks.
    pub fn asking(&self, lane: &Lane) -> Asking {
        let is_first = |found: Option<&Lane>| found.is_some_and(|it| it.id == lane.id);
        match self {
            _ if self.asking_to_close && is_first(self.lanes.iter().find(|it| it.is_busy())) => {
                Asking::Close
            }
            _ if lane.asking_to_stop => Asking::Stop,
            _ if self.asking_to_forget.is_some() && is_first(self.lanes.first()) => Asking::Forget,
            _ => Asking::Nothing,
        }
    }

    /// Whether everything that is going on can be left for later.
    pub fn can_all_wait(&self) -> bool {
        let copies = self.lanes.iter().filter(|lane| lane.audit().is_none());
        let is_waiting = self.queue.iter().any(|waiting| waiting.job.audit().is_none());
        (self.is_copying() || is_waiting)
            && copies.filter_map(|lane| lane.sight.as_ref()).all(|sight| sight.can_wait)
    }

    /// Which one is in the way of that one.
    pub fn waits_for(&self, waiting: &Waiting) -> Option<&str> {
        // While it is being found out there is nothing to say.
        waiting.disks.get()?;
        let running = self.lanes.iter().filter(|lane| lane.is_busy());
        let mut running = running.filter(|lane| may_be_the_same(&lane.disks, &waiting.disks));
        if let Some(sight) = running.next().and_then(|lane| lane.sight.as_ref()) {
            return Some(&sight.route.from);
        }
        let before = self.queue.iter().take_while(|it| it.id != waiting.id);
        let mut before = before.filter(|it| may_be_the_same(&it.disks, &waiting.disks));
        before.next().map(|it| it.route.from.as_str())
    }

    pub fn lane(&self, id: u64) -> Option<&Lane> {
        self.lanes.iter().find(|lane| lane.id == id)
    }

    fn lane_mut(&mut self, id: u64) -> Option<&mut Lane> {
        self.lanes.iter_mut().find(|lane| lane.id == id)
    }

    /// The list of files of that copy, if it is on the screen.
    pub fn shown_list_of(&mut self, id: u64) -> Option<&mut List> {
        if let Some(lane) = self.lanes.iter_mut().find(|lane| lane.id == id) {
            let is_shown = matches!(lane.panel(), Panel::Detail);
            return lane.list.as_mut().filter(|_| is_shown);
        }
        let waiting = self.queue.iter_mut().find(|waiting| waiting.id == id)?;
        waiting.is_open.then_some(&mut waiting.list)
    }

    /// The one that the keyboard goes to: the last one that was touched, or the first one there is.
    pub fn shown_list(&mut self) -> Option<&mut List> {
        let ids = self.lanes.iter().map(|lane| lane.id);
        let all: Vec<u64> =
            [self.hand].into_iter().chain(ids).chain(self.queue.iter().map(|it| it.id)).collect();
        let id = all.into_iter().find(|&id| self.shown_list_of(id).is_some())?;
        self.shown_list_of(id)
    }

    /// The one with the mouse over it, or else the same one.
    pub fn list_below(&mut self) -> Option<&mut List> {
        let below = self.over.map(|(id, _)| id).filter(|&id| self.shown_list_of(id).is_some());
        match below {
            Some(id) => self.shown_list_of(id),
            None => self.shown_list(),
        }
    }

    /// The first copy that there is something to see of.
    pub fn first(&self) -> u64 {
        self.lanes.iter().find(|lane| lane.can_open()).map_or(0, |lane| lane.id)
    }

    pub fn stop_typing(&mut self) {
        let lanes = self.lanes.iter_mut().filter_map(|lane| lane.list.as_mut());
        let waiting = self.queue.iter_mut().map(|waiting| &mut waiting.list);
        lanes.chain(waiting).for_each(|list| list.is_typing = false);
    }

    /// The person chose where to copy those, or where to move them.
    pub fn bring(&mut self, sources: Vec<PathBuf>, folder: &Path, moves: bool) {
        if self.closing.is_some() {
            return;
        }
        if !self.is_busy() {
            // Whoever begins something else has already seen how the last ones ended.
            self.put_away();
            self.lanes[0].stripped = 0;
        }
        self.moves = false;
        self.offered = None;
        let sums = self.sums && (self.verify || moves);
        for wish in wishes(sources, folder, self.verify) {
            self.enqueue(Job::New(Wish { moves, sums, ..wish }), None);
        }
    }

    /// Checks a folder, or makes its list.
    pub fn audit(&mut self, audit: Audit) {
        if self.closing.is_some() {
            return;
        }
        if !self.is_busy() {
            self.put_away();
            self.lanes[0].stripped = 0;
        }
        self.offered = None;
        self.enqueue(Job::Audit(audit), None);
    }

    /// Somebody brought a list of sums. If it was `is_chosen` to be checked, it begins as soon as it is
    /// known where its files are. Otherwise, it may also be something to copy.
    pub fn offer(&mut self, list: PathBuf, is_chosen: bool) {
        let (tell, hears) = channel();
        let its = list.clone();
        // Its drive may take a while.
        thread::spawn(move || {
            let (control, progress) = (Control::new(), Progress::default());
            let folder = its.parent().unwrap_or(&its);
            let _ = tell.send(audit::peek(&Request::new(folder, &its, &control, &progress)));
        });
        self.offered = Some(Offer { list, is_chosen, hears: Some(hears), peek: None });
    }

    /// What is known of the list that was offered, and what to do because of that.
    fn hear_of_offer(&mut self) -> Option<Effect> {
        let offer = self.offered.as_mut()?;
        let peek = match offer.hears.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(io::Error::other(words::broke())),
            Ok(peek) => peek,
        };
        offer.hears = None;
        if !offer.is_chosen && peek.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
        {
            // It only has the name of one.
            let files = vec![self.offered.take()?.list];
            return Some(Effect::AskDestination { files, moves: false });
        }
        let begins = offer.is_chosen && peek.is_ok();
        offer.peek = Some(peek.map_err(|error| words::trouble::audit(&error, true)));
        if begins { self.check_offered() } else { None }
    }

    /// Begins, or asks where the files are.
    fn check_offered(&mut self) -> Option<Effect> {
        let offer = self.offered.take()?;
        if matches!(&offer.peek, Some(Ok(peek)) if !peek.is_there) {
            return Some(Effect::AskFolderOf(offer.list));
        }
        self.audit(Audit::of_list(&offer.list));
        None
    }

    /// What ended with trouble goes to the pending ones, and only one place is left.
    fn put_away(&mut self) {
        for lane in &mut self.lanes {
            if !lane.troubles.is_empty() {
                let troubles = mem::take(&mut lane.troubles).into_iter();
                self.pending.extend(troubles.filter_map(|it| it.old).map(Pending::new));
                lane.is_open = false;
            }
        }
        self.lanes.truncate(1);
    }

    fn enqueue(&mut self, job: Job, lane: Option<u64>) {
        self.wait(job, lane, false);
        self.next();
    }

    fn wait(&mut self, job: Job, lane: Option<u64>, is_first: bool) {
        self.last_id += 1;
        let (root, only) = job.files();
        let disks = Later::default();
        let (tell, whose) = (Arc::clone(&disks), job.destination());
        // If its drive never answers, it waits until somebody says otherwise.
        thread::spawn(move || {
            // What is not here is in nobody's way.
            let _ = tell.set(whose.real().map(|real| Disks::of(&real)).unwrap_or_default());
        });
        let waiting = Waiting {
            id: self.last_id,
            route: job.route(),
            job,
            disks,
            lane,
            is_urgent: false,
            list: List::new(root, only, Arc::default()),
            is_open: false,
        };
        if is_first {
            self.queue.push_front(waiting);
        } else {
            self.queue.push_back(waiting);
        }
    }

    /// Begins what does not have to wait: two copies at once to the same disk only get in the way,
    /// but to another one nobody has to wait for anybody.
    fn next(&mut self) {
        if self.closing.is_some() {
            return;
        }
        let mut place = 0;
        while place < self.queue.len() {
            let waiting = &self.queue[place];
            let running = self.lanes.iter().filter(|lane| lane.is_busy()).map(|lane| &lane.disks);
            // Those that arrived before go first too.
            let mut before = running.chain(self.queue.iter().take(place).map(|it| &it.disks));
            if !waiting.is_urgent && before.any(|disks| may_be_the_same(disks, &waiting.disks)) {
                place += 1;
                continue;
            }
            let Some(waiting) = self.queue.remove(place) else { return };
            let is_free = |lane: &Lane| !lane.is_busy();
            let own = self.lanes.iter().position(|it| is_free(it) && Some(it.id) == waiting.lane);
            // The place of one that ended badly is not taken while there may be another.
            let clean = || self.lanes.iter().position(|it| is_free(it) && it.troubles.is_empty());
            let only = self.lanes.len() == 1 && is_free(&self.lanes[0]);
            let place_for_it = own.or_else(clean).or(only.then_some(0)).unwrap_or_else(|| {
                self.last_id += 1;
                self.lanes.push(Lane::new(self.last_id));
                self.lanes.len() - 1
            });
            let lane = &mut self.lanes[place_for_it];
            if self.hand == waiting.id {
                self.hand = lane.id;
            }
            lane.begin(waiting, self.store.clone());
            self.asking_to_forget = None;
        }
    }

    /// Looks at how everything goes.
    pub fn tick(&mut self, at: Instant) -> Vec<Effect> {
        self.now = at;
        self.hear_of_drives();
        for waiting in &mut self.queue {
            waiting.list.hear();
        }
        let was_busy = self.is_busy();
        let mut has_ended = false;
        for place in 0..self.lanes.len() {
            let lane = &mut self.lanes[place];
            let end = lane.look(at);
            // Whoever asks again for a copy that was waiting is going on with that one.
            if let Some(id) = lane.sight.as_ref().and_then(|sight| sight.id) {
                self.pending.retain(|pending| pending.old.id != id);
            }
            let Some(end) = end else { continue };
            has_ended = true;
            let id = lane.id;
            let (job, pending) = lane.ended(end);
            if let Some(job) = job {
                self.wait(job, Some(id), true);
            }
            if let Some(pending) = pending {
                self.pending.push(pending);
                self.look_for_drives();
            }
        }
        if has_ended {
            self.asking_to_close &= self.is_busy();
        }
        if let Some(since) = self.closing {
            // What was halfway is found again the next time.
            let is_over = !self.is_busy() || at.duration_since(since) > PATIENCE;
            return if is_over { vec![Effect::Exit] } else { Vec::new() };
        }
        self.next();
        let attention = (was_busy && !self.is_busy()).then_some(Effect::CallAttention);
        attention.into_iter().chain(self.hear_of_offer()).collect()
    }

    pub fn press(&mut self, (id, button): Spot, at: Instant) -> Vec<Effect> {
        self.now = at;
        let effects = self.press_common(button, at).unwrap_or_else(|| self.press_lane(id, button));
        // The answer has to be seen at once.
        for lane in &mut self.lanes {
            lane.sight = lane.running.as_ref().map(|(_, running)| running.look());
        }
        effects
    }

    /// The ones that are about the whole window. `None` if it is not one of them.
    fn press_common(&mut self, button: Button, at: Instant) -> Option<Vec<Effect>> {
        let is_busy = self.is_busy();
        match button {
            Button::Menu => return Some(vec![Effect::Menu]),
            Button::Minimize => return Some(vec![Effect::Minimize]),
            // Whoever insists while it is stopping does not want to wait.
            Button::Close if !is_busy || self.closing.is_some() => return Some(vec![Effect::Exit]),
            Button::Close => self.asking_to_close = true,
            Button::ToMove(moves) => self.moves = moves,
            Button::ChooseFiles => return Some(vec![Effect::Choose { folder: false }]),
            Button::ChooseFolder => return Some(vec![Effect::Choose { folder: true }]),
            Button::StopForGood | Button::Postpone if self.asking_to_close => {
                let forget = button == Button::StopForGood;
                for (_, running) in self.lanes.iter().filter_map(|lane| lane.running.as_ref()) {
                    if forget { running.stop() } else { running.postpone() }
                }
                self.leave_queue(forget);
                self.asking_to_close = false;
                self.closing = Some(at);
            }
            Button::Pending if !is_busy => {
                self.put_away();
                self.lanes[0].done = None;
                self.lanes[0].is_open = false;
                self.look_for_drives();
            }
            Button::PickUp(index) if index < self.pending.len() => {
                let pending = self.pending.remove(index);
                self.enqueue(pending.old.into(), None);
            }
            Button::PickUpAll => {
                let (here, gone): (Vec<_>, Vec<_>) = mem::take(&mut self.pending)
                    .into_iter()
                    .partition(|pending| pending.is_here != Some(false));
                self.pending = gone;
                here.into_iter().for_each(|pending| self.enqueue(pending.old.into(), None));
            }
            Button::Forget(index) => {
                self.asking_to_forget = self.pending.get(index).map(|pending| pending.old.id);
            }
            Button::KeepPending => self.asking_to_forget = None,
            Button::ForgetForGood => self.forget(),
            Button::Shade(shade) => {
                self.looks.shade = shade;
                return Some(vec![Effect::Wear(self.looks)]);
            }
            Button::Edge(edge) => {
                self.looks.bare = !edge;
                return Some(vec![Effect::Wear(self.looks)]);
            }
            Button::Accent(accent) => {
                self.looks.accent = accent;
                return Some(vec![Effect::Wear(self.looks)]);
            }
            Button::LooksReady => self.is_dressing = false,
            Button::CheckOffered => return Some(self.check_offered().into_iter().collect()),
            Button::CopyOffered => {
                let files: Vec<_> =
                    self.offered.take().map(|offer| offer.list).into_iter().collect();
                return Some(vec![Effect::AskDestination { files, moves: false }]);
            }
            Button::LeaveOffered => self.offered = None,
            _ => return None,
        }
        Some(Vec::new())
    }

    /// The ones that are about one copy.
    fn press_lane(&mut self, id: u64, button: Button) -> Vec<Effect> {
        self.hand = id;
        let naming = self.naming;
        if button == Button::KeepCopying {
            self.asking_to_close = false;
        }
        let Some(lane) = self.lane_mut(id) else {
            self.press_waiting(id, button);
            return Vec::new();
        };
        let running = lane.running.as_ref().map(|(_, running)| running);
        let mut jobs = Vec::new();
        match (button, running) {
            (Button::Pause, Some(running)) => running.pause(),
            (Button::GoOn, Some(running)) => running.go_on(),
            (Button::Stop, Some(_)) => lane.asking_to_stop = true,
            (Button::KeepCopying, _) => lane.asking_to_stop = false,
            (Button::StopForGood, Some(running)) => {
                running.stop();
                lane.asking_to_stop = false;
            }
            (Button::Postpone, Some(running)) => {
                running.postpone();
                lane.asking_to_stop = false;
            }
            (Button::Skip, Some(running)) => running.answer(Decision::Skip, lane.same_for_all),
            (Button::Replace, Some(running)) => {
                running.answer(Decision::Replace, lane.same_for_all);
            }
            (Button::KeepBoth, Some(running)) => {
                running.answer(Decision::KeepBoth(naming), lane.same_for_all);
            }
            (Button::SameForAll, _) => lane.same_for_all ^= true,
            (Button::OpenFolder, _) => {
                let folder = lane.done.as_ref().map(|done| done.route.folder.clone());
                return folder.map(Effect::Open).into_iter().collect();
            }
            (Button::Detail, _) => {
                lane.is_open ^= lane.can_open() && lane.audit().is_none();
                if let Some(list) = lane.list.as_mut().filter(|_| lane.is_open) {
                    list.show();
                }
                if lane.is_open {
                    self.close_others(id);
                }
            }
            (Button::Retry(index), _) => jobs.extend(lane.retry(index)),
            (Button::RetryAll, _) => jobs = lane.retry_all(),
            (Button::Check, None) => {
                jobs.extend(lane.done.as_ref().and_then(Done::check).map(Job::Audit));
            }
            (Button::CopyList, _) => return vec![Effect::CopyText(lane.problems())],
            _ => self.press_list(id, button),
        }
        jobs.into_iter().for_each(|job| self.enqueue(job, Some(id)));
        Vec::new()
    }

    /// The same, for one that has not begun.
    fn press_waiting(&mut self, id: u64, button: Button) {
        let Some(place) = self.queue.iter().position(|waiting| waiting.id == id) else { return };
        match button {
            Button::StartNow => {
                self.queue[place].is_urgent = true;
                self.next();
            }
            Button::LeaveQueue => {
                let waiting = self.queue.remove(place);
                // What had already begun some other time is not forgotten for this.
                if let Some(Waiting { job: Job::Resume(again), list, .. }) = waiting {
                    let kept = self.store.as_ref().map(|it| it.note(again.old.id, &list.unwanted));
                    drop(kept);
                    self.pending.push(Pending::new(again.old));
                    self.look_for_drives();
                }
                // It may have been in the way of another one.
                self.next();
            }
            Button::Detail if self.queue[place].job.audit().is_none() => {
                let waiting = &mut self.queue[place];
                waiting.is_open ^= true;
                if waiting.is_open {
                    waiting.list.show();
                    self.close_others(id);
                }
            }
            _ => self.press_list(id, button),
        }
    }

    /// Two lists at once may not fit on the screen.
    fn close_others(&mut self, id: u64) {
        let lanes = self.lanes.iter_mut().filter(|lane| lane.id != id);
        lanes.for_each(|lane| lane.is_open = false);
        let queue = self.queue.iter_mut().filter(|waiting| waiting.id != id);
        queue.for_each(|waiting| waiting.is_open = false);
    }

    fn press_list(&mut self, id: u64, button: Button) {
        let (keys, at) = (self.keys, self.now);
        let Some(list) = self.shown_list_of(id) else { return };
        match button {
            Button::Row(index) => list.click(index, keys, at),
            Button::Fold(index) => list.fold(index),
            Button::TakeOut(index) => list.take_out(index),
            Button::PutBack(index) => list.put_back(index),
            Button::TakeOutChosen => list.take_out_chosen(),
            Button::Search => list.is_typing = true,
            Button::ClearSearch => list.seek(String::new()),
            _ => {}
        }
    }

    /// The computer is shutting down. It says whether everything is already stopped.
    pub fn shut_down(&mut self, at: Instant) -> bool {
        if self.is_busy() && self.closing.is_none() {
            for (_, running) in self.lanes.iter().filter_map(|lane| lane.running.as_ref()) {
                running.postpone();
            }
            self.closing = Some(at);
            self.leave_queue(false);
        }
        !self.is_busy() || self.tick(at).contains(&Effect::Exit)
    }

    /// Those that did not begin are written down too, or forgotten.
    fn leave_queue(&mut self, forget: bool) {
        for waiting in self.queue.drain(..) {
            if let (false, Some(store)) = (forget, &self.store) {
                let _ = waiting.job.keep(store, &waiting.list.unwanted);
            }
        }
    }

    fn forget(&mut self) {
        let Some(id) = self.asking_to_forget.take() else { return };
        let Some(place) = self.pending.iter().position(|pending| pending.old.id == id) else {
            return;
        };
        if let Some(Err(error)) = self.store.as_ref().map(|store| store.forget(id)) {
            let failures = vec![Failure {
                path: self.pending[place].route.from.clone(),
                why: words::trouble::system(&error),
                relative: None,
            }];
            let lane = &mut self.lanes[0];
            lane.troubles.push(Trouble { old: None, failures, more: 0 });
            lane.is_open = true;
            return;
        }
        self.pending.remove(place);
        for lane in &mut self.lanes {
            if lane.done.as_ref().is_some_and(|done| done.id == Some(id)) {
                lane.done = None;
            }
        }
    }

    /// Finds out which of the pending ones can go on now.
    pub fn look_for_drives(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let places: Vec<(u64, Place, Place)> = self
            .pending
            .iter()
            .map(|Pending { old, .. }| {
                (old.id, old.order.source.clone(), old.order.destination.clone())
            })
            .collect();
        let (tell, hear) = channel();
        // If nobody listens anymore, it ends.
        thread::spawn(move || {
            for (id, from, to) in places {
                if tell.send((id, from.find().is_some() && to.find().is_some())).is_err() {
                    return;
                }
            }
        });
        self.drives = Some(hear);
    }

    fn hear_of_drives(&mut self) {
        while let Some(drives) = &self.drives {
            match drives.try_recv() {
                Ok((id, is_here)) => {
                    if let Some(it) = self.pending.iter_mut().find(|it| it.old.id == id) {
                        it.is_here = Some(is_here);
                    }
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.drives = None,
            }
        }
    }
}

/// Whether it is worth showing how far it is, and not only its name.
pub fn is_watched(file: &fiu_core::copy::Active) -> bool {
    file.size >= BIG && file.doing != fiu_core::copy::Doing::Waiting
}

fn carried(job: &Job) -> &[Failure] {
    match job {
        Job::Resume(again) => &again.carried,
        Job::New(_) | Job::Audit(_) => &[],
    }
}

/// Whether trying those also tries this one. An empty list means everything.
fn is_among(failure: &Failure, among: &[PathBuf]) -> bool {
    among.is_empty()
        || failure.relative.as_ref().is_some_and(|it| among.iter().any(|path| it.starts_with(path)))
}

fn try_again(old: Unfinished, among: Vec<PathBuf>, failures: Vec<Failure>, more: u64) -> Job {
    if among.is_empty() {
        return old.into();
    }
    // What is not about one file will be told again if it is still there.
    let carried = failures
        .into_iter()
        .filter(|failure| failure.relative.is_some() && !is_among(failure, &among))
        .collect();
    Job::Resume(Box::new(Again { old, among: Some(among), carried, more }))
}

/// Done without having to copy it now.
pub fn settled(now: &Snapshot) -> u64 {
    now.confirmed_bytes + now.left_bytes + now.kept_bytes
}

/// The work that is done, and all there is to do. Copying a file is half of the work if it is also
/// going to be checked, so that the percentage and the time left count both. Moving it takes as much
/// again: before its original goes away, both are read once more.
pub fn work(now: &Snapshot, verifies: bool, moves: bool) -> (u64, u64) {
    let done =
        if verifies { (now.copied_bytes + now.compared_bytes) / 2 } else { now.copied_bytes };
    let all = now.found_bytes.saturating_sub(settled(now));
    if moves { (done + now.checked_again_bytes, all + going_away(now)) } else { (done, all) }
}

/// What will be compared once more, because its original goes away.
fn going_away(now: &Snapshot) -> u64 {
    now.found_bytes.saturating_sub(now.left_bytes)
}

/// How much of everything is done, from 0 to 1, counting what was already there.
pub fn part_done(now: &Snapshot, verifies: bool, moves: bool) -> f32 {
    let (done, all) = work(now, verifies, moves);
    let there = settled(now);
    ((there + done) as f64 / (there + all).max(1) as f64).min(1.0) as f32
}

/// How much is copied and how much is finished, from 0 to 1.
pub fn parts(now: &Snapshot, verifies: bool, moves: bool) -> (f32, f32) {
    if now.found_bytes == 0 {
        // Empty files and empty folders weigh nothing.
        let done = if now.all_found { 1.0 } else { 0.0 };
        return (done, done);
    }
    let part =
        |bytes: u64| ((bytes + settled(now)) as f64 / now.found_bytes as f64).min(1.0) as f32;
    let finished = if verifies { now.compared_bytes } else { now.published_bytes };
    // A file that arrives counts whole, even if part of it was already there.
    let (copied, mut finished) = (part(now.copied_bytes), part(finished.min(now.copied_bytes)));
    if moves && going_away(now) > 0 {
        // It is not finished until the original goes away.
        let again = (now.checked_again_bytes as f64 / going_away(now) as f64).min(1.0) as f32;
        finished = (finished + again) / 2.0;
    }
    (copied, finished)
}

/// Whether everything is there, and all that is missing is to read back the last of it.
pub fn is_last_check(now: &Snapshot, verifies: bool) -> bool {
    verifies
        && now.all_found
        && now.found_bytes > 0
        && now.copied_bytes + settled(now) >= now.found_bytes
}

fn untold(summary: &Summary) -> u64 {
    (summary.conflicts + summary.errors).saturating_sub(summary.problems.len() as u64)
}

fn lines(end: &End, route: &Route) -> Vec<Failure> {
    let mut lines = Vec::new();
    if let Some(summary) = &end.summary {
        if let Some((path, reason)) = &summary.rejected {
            let why = words::trouble::rejection(*reason).into();
            lines.push(Failure { path: path.display().to_string(), why, relative: None });
        }
        lines.extend(summary.problems.iter().map(|problem| Failure::from(&**problem)));
    }
    let whole =
        |why: &String| Failure { path: route.from.clone(), why: why.clone(), relative: None };
    lines.extend(end.trouble.iter().map(whole));
    lines
}

/// What to copy, for some things that are dropped on a folder. Those that come from the same folder
/// go together.
fn wishes(sources: Vec<PathBuf>, folder: &Path, verify: bool) -> Vec<Wish> {
    let mut wishes: Vec<Wish> = Vec::new();
    let mut groups: Vec<(PathBuf, Vec<OsString>)> = Vec::new();
    for source in sources {
        match (source.parent(), source.file_name()) {
            (Some(parent), Some(name)) => {
                match groups.iter_mut().find(|(from, _)| from == parent) {
                    Some((_, names)) if names.iter().any(|other| other == name) => {}
                    Some((_, names)) => names.push(name.to_owned()),
                    None => groups.push((parent.to_owned(), vec![name.to_owned()])),
                }
            }
            // A whole drive goes to a folder with its name, not all over the place.
            _ => {
                let label = Place::of(&source).map(|place| place.label).unwrap_or_default();
                let destination = folder.join(drive_name(&source, &label.to_string_lossy()));
                let (only, moves, sums) = (None, false, false);
                wishes.push(Wish { source, destination, only, moves, verify, sums });
            }
        }
    }
    // Even one alone: that way it is also asked about if it already exists.
    wishes.extend(groups.into_iter().map(|(source, names)| Wish {
        source,
        destination: folder.to_owned(),
        only: Some(names),
        moves: false,
        verify,
        sums: false,
    }));
    wishes
}

/// A folder name for a whole drive: its label or, without one, its letter or the shared folder.
fn drive_name(drive: &Path, label: &str) -> String {
    let path = drive.to_string_lossy();
    let plain = path.trim_end_matches(['\\', ':']);
    let name = if label.trim().is_empty() {
        plain.rsplit('\\').next().unwrap_or(plain).to_owned()
    } else {
        label.replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "-")
    };
    let name = name.trim().trim_end_matches('.');
    if name.chars().count() == 1 { words::drive(name) } else { name.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fiu_core::copy::Unwanted;
    use fiu_lab::folder::Folder;
    use std::fs;
    use std::thread::sleep;

    struct Scene {
        folder: Folder,
        app: App,
    }

    impl Scene {
        fn new() -> Self {
            let folder = Folder::new();
            fs::create_dir_all(folder.join("photos/trip")).unwrap();
            fs::create_dir(folder.join("backup")).unwrap();
            for name in ["photos/1.jpg", "photos/2.jpg", "photos/trip/3.jpg", "loose.txt"] {
                fs::write(folder.join(name), name.repeat(1000)).unwrap();
            }
            let app = App::new(Some(Self::store(&folder)), true, Looks::default());
            Self { folder, app }
        }

        fn store(folder: &Folder) -> Store {
            Store::at(folder.join("state"))
        }

        fn drop_on_backup(&mut self, names: &[&str]) {
            let sources = names.iter().map(|name| self.folder.join(name)).collect();
            self.app.bring(sources, &self.folder.join("backup"), false);
        }

        fn press(&mut self, button: Button) -> Vec<Effect> {
            self.app.press((self.app.lanes[0].id, button), Instant::now())
        }

        /// Lets it go on until something is true, and returns what it asked for.
        #[track_caller]
        fn until(&mut self, enough: impl Fn(&App) -> bool) -> Vec<Effect> {
            let start = Instant::now();
            let mut effects = Vec::new();
            while !enough(&self.app) {
                assert!(start.elapsed() < Duration::from_secs(20), "it takes too long");
                sleep(Duration::from_millis(5));
                effects.extend(self.app.tick(Instant::now()));
            }
            effects
        }

        fn reads(&self, name: &str) -> String {
            fs::read_to_string(self.folder.join("backup").join(name)).unwrap()
        }
    }

    fn is_asking(app: &App) -> bool {
        matches!(app.lanes[0].panel(), Panel::Question(_))
    }

    #[track_caller]
    fn assert_ended(app: &App, ending: Ending) {
        assert_eq!(app.lanes[0].done.as_ref().map(|done| done.ending), Some(ending));
    }

    #[test]
    fn what_is_dropped_together_arrives_together() {
        let mut scene = Scene::new();
        scene.drop_on_backup(&["photos", "loose.txt"]);
        assert!(scene.app.is_busy());
        let effects = scene.until(|app| !app.is_busy());
        assert_eq!(effects, [Effect::CallAttention]);
        assert_ended(&scene.app, Ending::Whole);
        assert_eq!(scene.reads("photos/trip/3.jpg"), "photos/trip/3.jpg".repeat(1000));
        assert_eq!(scene.reads("loose.txt"), "loose.txt".repeat(1000));
        assert_eq!(parts(&scene.app.lanes[0].done.as_ref().unwrap().last, true, false), (1.0, 1.0));
        let [Effect::Open(folder)] = &scene.press(Button::OpenFolder)[..] else { panic!() };
        assert!(folder.ends_with("backup") && folder.is_dir(), "{folder:?}");
        assert_eq!(scene.press(Button::Close), [Effect::Exit]);
    }

    fn report(app: &App) -> &Audited {
        let report = app.lanes[0].done.as_ref().unwrap().report.as_ref().unwrap();
        report.found.as_ref().unwrap()
    }

    #[test]
    fn a_copy_leaves_a_list_and_its_files_can_be_checked() {
        let mut scene = Scene::new();
        scene.drop_on_backup(&["photos"]);
        scene.until(|app| !app.is_busy());
        assert!(scene.app.lanes[0].done.as_ref().unwrap().check().is_none(), "nobody asked for it");
        scene.press(Button::Check);
        assert!(!scene.app.is_busy());
        fs::remove_dir_all(scene.folder.join("backup/photos")).unwrap();

        scene.app.sums = true;
        scene.drop_on_backup(&["photos"]);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        let (list, 0) = scene.app.lanes[0].done.as_ref().unwrap().list.clone().unwrap() else {
            panic!()
        };
        assert_eq!(list, scene.folder.join("backup/photos.sha256"), "it has the name of what came");
        assert!(scene.app.is_settled());

        fs::write(scene.folder.join("backup/mine.txt"), "it has nothing to do with it").unwrap();
        scene.press(Button::Check);
        assert!(scene.app.is_busy() && !scene.app.is_copying());
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert_eq!((report(&scene.app).findings.good, report(&scene.app).extras), (3, 0));
        assert!(!scene.app.is_settled(), "the answer stays until somebody reads it");
        assert_eq!(scene.app.lanes[0].done.as_ref().unwrap().route.shown(), "photos");

        fs::write(scene.folder.join("backup/photos/1.jpg"), "changed").unwrap();
        fs::remove_file(scene.folder.join("backup/photos/2.jpg")).unwrap();
        fs::write(scene.folder.join("backup/photos/new.jpg"), "new").unwrap();
        scene.press(Button::Check);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::WithTrouble);
        let found = report(&scene.app);
        assert_eq!((found.findings.good, found.wrong(), found.files(), found.extras), (1, 2, 3, 1));
        let [Effect::CopyText(text)] = &scene.press(Button::CopyList)[..] else { panic!() };
        assert!(text.contains("photos\\1.jpg\t") && text.contains("photos\\2.jpg\t"), "{text}");

        // Somebody took the list away.
        fs::remove_file(list).unwrap();
        scene.press(Button::Check);
        scene.until(|app| !app.is_busy());
        let done = scene.app.lanes[0].done.as_ref().unwrap();
        assert!(done.ending == Ending::WithTrouble && done.report.as_ref().unwrap().found.is_err());
    }

    #[test]
    fn without_verifying_there_is_no_list_unless_it_moves() {
        for (moves, verify) in [(false, false), (false, true), (true, false)] {
            let mut scene = Scene::new();
            (scene.app.sums, scene.app.verify) = (true, verify);
            let sources = vec![scene.folder.join("loose.txt")];
            scene.app.bring(sources, &scene.folder.join("backup"), moves);
            let Some((Job::New(wish), _)) = &scene.app.lanes[0].running else { panic!() };
            assert_eq!(wish.sums, moves || verify);
            scene.until(|app| !app.is_busy());
            // Inside one drive nothing is read.
            let has_list = scene.folder.join("backup/loose.txt.sha256").exists();
            assert_eq!(has_list, verify && !moves);
        }
    }

    #[test]
    fn a_list_is_offered_to_be_checked_or_copied() {
        let mut scene = Scene::new();
        let audit = Audit { folder: scene.folder.join("photos"), list: None };
        scene.app.audit(audit);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        let list = report(&scene.app).list.clone().unwrap();
        assert!(list.ends_with("photos/photos.sha256"), "{list:?}");
        assert!(scene.app.lanes[0].done.as_ref().unwrap().check().is_none());

        let heard = |app: &App| app.offered.as_ref().is_none_or(|offer| offer.peek.is_some());
        scene.app.offer(list.clone(), false);
        assert!(scene.app.is_looking() && !scene.app.is_settled());
        assert!(scene.until(heard).is_empty());
        let peek = scene.app.offered.as_ref().unwrap().peek.as_ref().unwrap().as_ref().unwrap();
        assert_eq!((peek.files, peek.is_there), (3, true));
        let copy = Effect::AskDestination { files: vec![list.clone()], moves: false };
        assert_eq!(scene.press(Button::CopyOffered), [copy]);
        scene.app.offer(list.clone(), false);
        scene.until(heard);
        scene.press(Button::LeaveOffered);
        assert!(scene.app.offered.is_none());
        scene.app.offer(list.clone(), false);
        // Nobody has to wait for the answer.
        scene.press(Button::CheckOffered);
        scene.until(|app| !app.is_busy());
        assert_eq!(report(&scene.app).findings.good, 3);

        // Whoever chose it to check does not have to say it again.
        scene.app.offer(list.clone(), true);
        scene.until(|app| app.is_busy());
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);

        // Away from its files, somebody has to say where they are.
        let away = scene.folder.join("backup/away.sha256");
        fs::rename(&list, &away).unwrap();
        for is_chosen in [true, false] {
            scene.app.offer(away.clone(), is_chosen);
            let mut effects = scene.until(heard);
            if !is_chosen {
                effects.extend(scene.press(Button::CheckOffered));
            }
            assert_eq!(effects, [Effect::AskFolderOf(away.clone())]);
        }

        // One that only has the name of a list is a file like any other.
        fs::write(&away, "nothing to see here").unwrap();
        scene.app.offer(away.clone(), false);
        let copy = Effect::AskDestination { files: vec![away.clone()], moves: false };
        assert_eq!(scene.until(heard), [copy]);
        scene.app.offer(away, true);
        assert!(scene.until(heard).is_empty());
        assert!(scene.app.offered.as_ref().unwrap().peek.as_ref().unwrap().is_err());
    }

    #[test]
    fn closing_while_it_only_reads_loses_nothing() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("photos/long.mp4"), vec![7; 200 << 20]).unwrap();
        scene.app.audit(Audit { folder: scene.folder.join("photos"), list: None });
        scene.press(Button::Pause);
        scene.until(|app| app.lanes[0].sight.as_ref().unwrap().paused);
        assert!(!scene.app.can_all_wait());
        // A copy to the same drive waits for it, and that one can be left for another day.
        scene.drop_on_backup(&["loose.txt"]);
        assert!(scene.app.can_all_wait() && scene.app.queue.len() == 1);
        scene.press(Button::Close);
        scene.press(Button::Postpone);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Stopped);
        assert!(!scene.folder.join("photos/photos.sha256").exists());
        assert_eq!(Scene::store(&scene.folder).unfinished().unwrap().len(), 1);
    }

    #[test]
    fn moving_takes_the_originals_away_and_only_lasts_once() {
        let mut scene = Scene::new();
        scene.press(Button::ToMove(true));
        assert!(scene.app.moves);
        let sources = ["photos", "loose.txt"].map(|name| scene.folder.join(name)).to_vec();
        scene.app.bring(sources, &scene.folder.join("backup"), true);
        assert!(!scene.app.moves, "the next one is a copy again");
        assert!(scene.app.lanes[0].is_moving_away());
        scene.until(|app| !app.is_busy());
        let done = scene.app.lanes[0].done.as_ref().unwrap();
        assert!(done.moves && done.renamed && done.id.is_none(), "it is the same drive");
        assert_eq!(scene.reads("photos/trip/3.jpg"), "photos/trip/3.jpg".repeat(1000));
        assert_eq!(scene.reads("loose.txt"), "loose.txt".repeat(1000));
        assert!(!scene.folder.join("photos").exists());
        assert!(!scene.folder.join("loose.txt").exists());
        assert!(scene.app.pending.is_empty());
    }

    #[test]
    fn moving_over_another_file_asks_and_skipping_keeps_the_original() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        let source = scene.folder.join("loose.txt");
        scene.app.bring(vec![source.clone()], &scene.folder.join("backup"), true);
        scene.until(is_asking);
        assert!(source.exists());
        scene.press(Button::Skip);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Skipped(1));
        assert_eq!(scene.reads("loose.txt"), "mine");
        assert_eq!(fs::read_to_string(&source).unwrap(), "loose.txt".repeat(1000));
    }

    #[test]
    fn nothing_is_moved_without_a_journal() {
        let mut scene = Scene::new();
        scene.app = App::new(None, true, Looks::default());
        let source = scene.folder.join("loose.txt");
        scene.app.bring(vec![source.clone()], &scene.folder.join("backup"), true);
        scene.until(|app| !app.is_busy());
        assert!(scene.app.lanes[0].troubles().all > 0);
        assert!(source.exists());
        assert!(!scene.folder.join("backup/loose.txt").exists());
    }

    #[test]
    fn things_from_two_places_wait_in_line() {
        let mut scene = Scene::new();
        scene.drop_on_backup(&["loose.txt", "photos/1.jpg", "photos/2.jpg"]);
        assert_eq!(scene.app.queue.len(), 1);
        scene.until(|app| !app.is_busy());
        assert!(scene.app.queue.is_empty());
        for name in ["loose.txt", "1.jpg", "2.jpg"] {
            assert!(scene.folder.join("backup").join(name).exists(), "{name}");
        }
        assert!(!scene.folder.join("backup/trip").exists(), "nobody asked for it");
    }

    #[test]
    fn it_asks_about_what_exists_and_does_as_told() {
        let mut scene = Scene::new();
        fs::create_dir(scene.folder.join("backup/photos")).unwrap();
        for name in ["1.jpg", "2.jpg"] {
            fs::write(scene.folder.join("backup/photos").join(name), "mine").unwrap();
        }
        for button in [Button::Skip, Button::KeepBoth, Button::Replace] {
            scene.drop_on_backup(&["photos"]);
            scene.until(is_asking);
            assert!(scene.app.is_busy());
            scene.press(Button::SameForAll);
            assert!(scene.app.lanes[0].same_for_all);
            scene.press(button);
            // The one inside `trip` arrives the first time, and from then on it exists too.
            scene.until(|app| !app.is_busy());
            assert_eq!(scene.app.lanes[0].troubles().all, 0, "{button:?}");
            match button {
                Button::Skip => {
                    assert_ended(&scene.app, Ending::Skipped(2));
                    assert_eq!(scene.reads("photos/1.jpg"), "mine");
                }
                Button::KeepBoth => {
                    assert_ended(&scene.app, Ending::Whole);
                    assert_eq!(scene.reads("photos/1.jpg"), "mine");
                    let names = fs::read_dir(scene.folder.join("backup/photos")).unwrap().count();
                    assert_eq!(names, 5, "two of each, and the folder");
                }
                _ => assert_eq!(scene.reads("photos/2.jpg"), "photos/2.jpg".repeat(1000)),
            }
        }
    }

    #[test]
    fn closing_while_it_copies_leaves_everything_pending() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        // The question holds it still.
        scene.drop_on_backup(&["loose.txt", "photos"]);
        scene.drop_on_backup(&["photos/1.jpg"]);
        scene.until(is_asking);
        assert_eq!(scene.press(Button::Close), []);
        assert_eq!(
            scene.app.asking(&scene.app.lanes[0]),
            Asking::Close,
            "it does not close without asking"
        );
        assert_eq!(scene.press(Button::KeepCopying), []);
        assert_eq!(scene.app.asking(&scene.app.lanes[0]), Asking::Nothing);
        scene.press(Button::Close);
        scene.press(Button::Postpone);
        let effects = scene.until(|app| !app.is_busy());
        assert_eq!(effects, [Effect::Exit]);

        scene.app = App::new(Some(Scene::store(&scene.folder)), true, Looks::default());
        assert_eq!(scene.app.pending.len(), 2);
        scene.until(|app| !app.is_looking());
        assert!(scene.app.pending.iter().all(|pending| pending.is_here == Some(true)));
        scene.press(Button::PickUpAll);
        scene.until(is_asking);
        scene.press(Button::Replace);
        scene.until(|app| !app.is_busy());
        assert!(scene.app.pending.is_empty());
        assert_eq!(scene.reads("loose.txt"), "loose.txt".repeat(1000));
        assert!(scene.folder.join("backup/1.jpg").exists());
        assert!(Scene::store(&scene.folder).unfinished().unwrap().is_empty());
    }

    #[test]
    fn asking_again_for_a_pending_copy_goes_on_with_it() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        for _ in 0..2 {
            scene.drop_on_backup(&["loose.txt"]);
            scene.until(is_asking);
            scene.press(Button::Postpone);
            scene.until(|app| !app.is_busy());
            assert_ended(&scene.app, Ending::Postponed);
            assert_eq!(scene.app.pending.len(), 1);
        }
    }

    #[test]
    fn postponing_lets_the_next_one_begin_and_can_be_resumed() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        scene.drop_on_backup(&["loose.txt"]);
        scene.drop_on_backup(&["photos"]);
        scene.until(is_asking);
        scene.press(Button::Postpone);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert_eq!(scene.reads("photos/1.jpg"), "photos/1.jpg".repeat(1000));
        assert_eq!(scene.app.pending.len(), 1);
        assert!(scene.app.pending[0].old.reached.is_some());

        scene.press(Button::PickUp(0));
        scene.until(is_asking);
        scene.press(Button::Postpone);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Postponed);
        // It asks before forgetting it, and then there is nothing to show.
        scene.press(Button::Forget(0));
        assert_eq!(scene.app.asking(&scene.app.lanes[0]), Asking::Forget);
        scene.press(Button::KeepPending);
        assert_eq!(scene.app.pending.len(), 1);
        scene.press(Button::Forget(0));
        scene.press(Button::ForgetForGood);
        assert!(scene.app.pending.is_empty() && scene.app.lanes[0].done.is_none());
        assert_eq!(scene.reads("loose.txt"), "mine");
        assert!(Scene::store(&scene.folder).unfinished().unwrap().is_empty());
    }

    fn resume_with_changed_verification(verify: bool, expected: Ending) {
        let mut scene = Scene::new();
        let store = Scene::store(&scene.folder);
        let save = |check| {
            let mut jobs = wishes(
                vec![scene.folder.join("photos/1.jpg")],
                &scene.folder.join("backup"),
                check,
            );
            Job::New(jobs.pop().unwrap()).keep(&store, &Unwanted::default()).unwrap();
        };
        save(!verify);
        scene.app = App::new(Some(store.clone()), !verify, Looks::default());
        assert_eq!(scene.app.pending.len(), 1);
        // The same copy was requested again while the offer was on screen.
        save(verify);
        scene.press(Button::PickUp(0));
        scene.until(|app| !app.is_busy());
        let last = &scene.app.lanes[0].done.as_ref().unwrap().last;
        assert!(last.published_bytes > 0);
        assert_eq!(last.compared_bytes, if verify { last.published_bytes } else { 0 });
        assert_ended(&scene.app, expected);
    }

    #[test]
    fn resuming_after_turning_off_verification_reports_unchecked() {
        resume_with_changed_verification(false, Ending::Unchecked);
    }

    #[test]
    fn resuming_after_turning_on_verification_reports_checked() {
        resume_with_changed_verification(true, Ending::Whole);
    }

    #[test]
    fn stopping_for_good_leaves_nothing_to_pick_up() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        scene.drop_on_backup(&["loose.txt"]);
        scene.until(is_asking);
        scene.press(Button::Stop);
        scene.press(Button::StopForGood);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Stopped);
        assert!(matches!(scene.app.lanes[0].panel(), Panel::Nothing));
        assert_eq!(scene.reads("loose.txt"), "mine");
        assert!(Scene::store(&scene.folder).unfinished().unwrap().is_empty());
    }

    #[test]
    fn what_was_in_use_can_be_tried_again() {
        let mut scene = Scene::new();
        let busy =
            fs::File::options().append(true).open(scene.folder.join("photos/1.jpg")).unwrap();
        scene.drop_on_backup(&["photos"]);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::WithTrouble);
        assert!(matches!(scene.app.lanes[0].panel(), Panel::Detail));
        assert_eq!(scene.app.lanes[0].troubles().retry_all, Retry::Now);
        let [Effect::CopyText(list)] = &scene.press(Button::CopyList)[..] else { panic!() };
        assert!(list.contains("1.jpg\t"), "{list}");
        drop(busy);
        scene.press(Button::RetryAll);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert_eq!(scene.app.lanes[0].troubles().all, 0);
    }

    #[test]
    fn one_file_can_be_tried_again_without_forgetting_the_others() {
        let mut scene = Scene::new();
        let hold = |name| fs::File::options().append(true).open(scene.folder.join(name)).unwrap();
        let (first, second) = (hold("photos/1.jpg"), hold("photos/2.jpg"));
        scene.drop_on_backup(&["photos"]);
        scene.until(|app| !app.is_busy());
        let find = |app: &App, name: &str| {
            app.lanes[0].troubles().list.iter().position(|(it, _)| it.path.ends_with(name)).unwrap()
        };
        drop(first);
        let index = find(&scene.app, "1.jpg");
        scene.press(Button::Retry(index));
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::WithTrouble);
        assert_eq!(scene.app.lanes[0].troubles().all, 1, "the other one is still there");
        assert_eq!(scene.reads("photos/1.jpg"), "photos/1.jpg".repeat(1000));
        drop(second);
        let index = find(&scene.app, "2.jpg");
        scene.press(Button::Retry(index));
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert!(Scene::store(&scene.folder).unfinished().unwrap().is_empty());
    }

    #[test]
    fn what_fails_while_it_copies_is_tried_again_at_the_end() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        let file = scene.folder.join("photos/1.jpg");
        let busy = fs::File::options().append(true).open(file).unwrap();
        // The question holds it still.
        scene.drop_on_backup(&["photos", "loose.txt"]);
        scene.until(|app| is_asking(app) && app.lanes[0].troubles().all == 1);
        drop(busy);
        assert_eq!(scene.app.lanes[0].troubles().list[0].1, Retry::Now);
        scene.press(Button::Retry(0));
        assert_eq!(scene.app.lanes[0].troubles().list[0].1, Retry::AtTheEnd);
        scene.press(Button::Skip);
        scene.until(|app| !app.is_busy());
        assert_eq!(scene.app.lanes[0].troubles().all, 0);
        assert_eq!(scene.reads("photos/1.jpg"), "photos/1.jpg".repeat(1000));
    }

    fn row_of(app: &mut App, name: &str) -> usize {
        let rows = &app.shown_list().expect("the list is not there").rows;
        let is_it = |path: &Path| path.file_name().is_some_and(|it| it == name);
        rows.iter().position(|row| row.path().is_some_and(is_it)).expect(name)
    }

    #[test]
    fn what_is_taken_out_of_the_list_does_not_arrive_and_can_come_back() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        fs::create_dir(scene.folder.join("photos/more")).unwrap();
        for name in ["photos/more/4.jpg", "photos/more/5.jpg"] {
            fs::write(scene.folder.join(name), name).unwrap();
        }
        // The question holds it still.
        scene.drop_on_backup(&["loose.txt", "photos"]);
        scene.press(Button::Detail);
        scene.until(is_asking);
        assert!(scene.app.shown_list().is_none(), "first, the question");
        scene.press(Button::Skip);
        scene.until(|app| !app.is_busy());

        fs::remove_dir_all(scene.folder.join("backup/photos")).unwrap();
        fs::write(scene.folder.join("photos/1.jpg"), "held").unwrap();
        let held = scene.folder.join("photos/trip/3.jpg");
        scene.drop_on_backup(&["photos"]);
        // Before the copy gets to them, or right after: whatever happens has to be told.
        scene.until(|app| app.lanes[0].list.as_ref().is_none_or(|list| !list.is_reading()));
        if scene.app.is_busy() {
            let trip = row_of(&mut scene.app, "trip");
            scene.press(Button::TakeOut(trip));
        }
        scene.until(|app| !app.is_busy());
        let done = scene.app.lanes[0].done.as_ref().unwrap();
        assert!(held.exists() && matches!(done.ending, Ending::Whole), "{:?}", done.ending);
        assert!(done.taken_out <= 1);
    }

    #[test]
    fn a_move_is_not_done_until_the_second_check_is() {
        let now = |copied, compared, again| Snapshot {
            found_bytes: 100,
            all_found: true,
            confirmed_bytes: 20,
            left_bytes: 10,
            copied_bytes: copied,
            compared_bytes: compared,
            checked_again_bytes: again,
            ..Snapshot::default()
        };
        let steps = [now(0, 0, 0), now(70, 0, 0), now(70, 70, 0), now(70, 70, 45), now(70, 70, 90)];
        let done = steps.each_ref().map(|now| part_done(now, true, true));
        assert!(done.is_sorted() && done[2] < 0.6 && done[4] == 1.0, "{done:?}");
        let bars = steps.each_ref().map(|now| parts(now, true, true));
        assert!(bars.iter().map(|bar| bar.1).is_sorted(), "{bars:?}");
        assert_eq!([bars[2].0, bars[4].0, bars[4].1], [1.0; 3], "{bars:?}");
        assert!(bars[2].1 < 0.6, "{bars:?}");
        // Copying has no second check.
        assert_eq!(part_done(&steps[2], true, false), 1.0);
        assert_eq!(parts(&steps[2], true, false), (1.0, 1.0));
    }

    #[test]
    fn a_file_is_taken_out_while_it_asks_about_another() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("loose 2.txt"), "loose 2.txt".repeat(1000)).unwrap();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        fs::write(scene.folder.join("backup/loose 2.txt"), "mine").unwrap();
        scene.drop_on_backup(&["loose.txt", "loose 2.txt", "photos"]);
        scene.until(is_asking);
        let list = scene.app.lanes[0].list.as_mut().unwrap();
        list.show();
        scene.until(|app| !app.lanes[0].list.as_ref().unwrap().is_reading());
        // Either worker can reach the question first. Leave the other file out.
        let Panel::Question(question) = scene.app.lanes[0].panel() else { panic!() };
        let (asked, waiting) = match question.name.as_str() {
            "loose.txt" => ("loose.txt", "loose 2.txt"),
            "loose 2.txt" => ("loose 2.txt", "loose.txt"),
            name => panic!("unexpected question about {name}"),
        };
        let list = scene.app.lanes[0].list.as_mut().unwrap();
        let place = |list: &List, name: &str| {
            list.rows.iter().position(|row| row.path() == Some(Path::new(name))).unwrap()
        };
        let other = place(list, waiting);
        list.take_out(other);
        assert_eq!(list.unwanted.list(), [Path::new(waiting)]);
        scene.press(Button::Replace);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert_eq!(scene.app.lanes[0].done.as_ref().unwrap().taken_out, 1);
        assert_eq!(scene.reads(asked), asked.repeat(1000));
        assert_eq!(scene.reads(waiting), "mine");
        let original = fs::read_to_string(scene.folder.join(waiting)).unwrap();
        assert_eq!(original, waiting.repeat(1000));
        assert!(Scene::store(&scene.folder).unfinished().unwrap().is_empty());
    }

    /// Two copies that ask, so that they stay there.
    fn two_that_ask() -> Scene {
        let mut scene = Scene::new();
        for name in ["loose.txt", "1.jpg"] {
            fs::write(scene.folder.join("backup").join(name), "mine").unwrap();
        }
        scene.drop_on_backup(&["loose.txt"]);
        scene.drop_on_backup(&["photos/1.jpg"]);
        scene.until(is_asking);
        scene.until(|app| app.queue.iter().all(|waiting| waiting.disks.get().is_some()));
        scene
    }

    #[test]
    fn what_goes_to_another_disk_does_not_wait() {
        let mut scene = two_that_ask();
        assert_eq!((scene.app.count(), scene.app.queue.len()), (1, 1), "it is the same disk");
        let waiting = &scene.app.queue[0];
        assert_eq!(scene.app.waits_for(waiting), Some("loose.txt"));
        // As if it went somewhere else.
        let far = Disks::of(Path::new(r"\\?\UNC\no.such.server\share\"));
        scene.app.queue[0].disks = Arc::new(OnceLock::from(far));
        assert_eq!(scene.app.waits_for(&scene.app.queue[0]), None);
        scene.app.tick(Instant::now());
        assert_eq!((scene.app.count(), scene.app.queue.len()), (2, 0));
        // Each one with its own question and its own answer.
        scene.until(|app| app.lanes.iter().all(|it| matches!(it.panel(), Panel::Question(_))));
        let second = scene.app.lanes[1].id;
        scene.app.press((second, Button::Replace), Instant::now());
        scene.until(|app| app.count() == 1);
        assert_eq!(scene.reads("1.jpg"), "photos/1.jpg".repeat(1000));
        assert!(is_asking(&scene.app) && !scene.app.is_settled());
        // The next one takes the place of the one that ended.
        scene.drop_on_backup(&["photos"]);
        scene.press(Button::Skip);
        scene.until(|app| !app.is_busy() && app.queue.is_empty());
        assert_eq!(scene.app.lanes.len(), 2);
        assert_eq!(scene.reads("loose.txt"), "mine");
        assert!(scene.folder.join("backup/photos/trip/3.jpg").exists());
        assert!(scene.app.is_settled());
    }

    #[test]
    fn whoever_waits_can_be_looked_at_hurried_or_left_out() {
        let mut scene = two_that_ask();
        let sources = ["photos/1.jpg", "photos/2.jpg", "photos/trip"];
        scene.drop_on_backup(&sources);
        let ids: Vec<u64> = scene.app.queue.iter().map(|waiting| waiting.id).collect();
        scene.app.press((ids[0], Button::LeaveQueue), Instant::now());
        assert_eq!(scene.app.queue.len(), 1);
        // Something is taken out of it before it begins.
        scene.app.press((ids[1], Button::Detail), Instant::now());
        scene.until(|app| !app.is_reading());
        let list = scene.app.shown_list_of(ids[1]).unwrap();
        let place = |name: &str| list.rows.iter().position(|it| it.path() == Some(Path::new(name)));
        let place = place("1.jpg").unwrap();
        scene.app.press((ids[1], Button::TakeOut(place)), Instant::now());
        scene.app.press((ids[1], Button::StartNow), Instant::now());
        assert_eq!((scene.app.count(), scene.app.queue.len()), (2, 0));
        assert!(scene.app.lanes[1].is_open, "its list is still there");
        scene.until(|app| app.count() == 1);
        assert_eq!(scene.app.lanes[1].done.as_ref().unwrap().taken_out, 1);
        assert_eq!(scene.reads("1.jpg"), "mine");
        assert_eq!(scene.reads("2.jpg"), "photos/2.jpg".repeat(1000));
        scene.press(Button::Skip);
        scene.until(|app| !app.is_busy());
        assert!(Scene::store(&scene.folder).unfinished().unwrap().is_empty());
    }

    #[test]
    fn what_was_taken_out_of_one_that_waits_is_remembered_when_closing() {
        let mut scene = two_that_ask();
        let id = scene.app.queue[0].id;
        scene.app.queue[0].list.unwanted.take_out(Path::new("1.jpg"));
        assert_eq!(id, scene.app.queue[0].id);
        scene.press(Button::Close);
        scene.press(Button::Postpone);
        scene.until(|app| !app.is_busy());
        scene.app = App::new(Some(Scene::store(&scene.folder)), true, Looks::default());
        assert_eq!(scene.app.pending.len(), 2);
        let mine = |it: &Pending| it.old.order.only.as_deref() == Some(&["1.jpg".into()]);
        let index = scene.app.pending.iter().position(mine).unwrap();
        scene.press(Button::PickUp(index));
        // It does not even ask about it.
        scene.until(|app| !app.is_busy());
        assert_eq!(scene.reads("1.jpg"), "mine");
        assert_eq!(scene.app.pending.len(), 1);
    }

    #[test]
    fn copying_something_onto_itself_is_explained() {
        let mut scene = Scene::new();
        let sources = vec![scene.folder.join("loose.txt")];
        let folder = scene.folder.path().to_owned();
        scene.app.bring(sources, &folder, false);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::WithTrouble);
        assert_eq!(scene.app.lanes[0].troubles().retry_all, Retry::No);
        // Beginning something else is enough to put it away.
        scene.drop_on_backup(&["photos"]);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert!(matches!(scene.app.lanes[0].panel(), Panel::Nothing));
    }

    #[test]
    fn a_whole_drive_gets_a_folder_of_its_own() {
        for (drive, label, expected) in [
            (r"E:\", "Photos", "Photos"),
            (r"E:\", "", words::drive("E").as_str()),
            (r"E:\", "a/b: c.", "a-b- c"),
            (r"\\server\share\", "", "share"),
        ] {
            assert_eq!(drive_name(Path::new(drive), label), expected);
        }
    }
}
