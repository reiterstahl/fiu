//! What the window is doing and what each click means. It never talks to Windows about windows: it
//! returns what it needs, and so it can be tested without a screen.

use crate::list::{Keys, List};
use crate::looks::{Looks, Shade};
use crate::pace::{Pace, Reached};
use crate::runner::{Again, End, Failure, Job, Phase, Question, Route, Running, Sight, Wish};
use crate::words;
use fiu_core::copy::{Decision, Naming, Snapshot, Summary, Unwanted};
use fiu_core::operation::{Store, Unfinished};
use fiu_core::volume::Place;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};
use std::{mem, thread};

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
}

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
    Looks,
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

pub struct App {
    store: Option<Store>,
    pub verify: bool,
    pub looks: Looks,
    /// Whether the window closes by itself when everything went well.
    pub leaves: bool,
    /// Whether what arrives next is to be moved. It only lasts for one time.
    pub moves: bool,
    running: Option<(Job, Running)>,
    pub queue: VecDeque<Job>,
    /// From the oldest to the newest.
    pub pending: Vec<Pending>,
    /// Which of them have both drives here. Asking may take a while, so another thread does it.
    drives: Option<Receiver<(u64, bool)>>,
    troubles: Vec<Trouble>,
    /// What failed in the one that is running.
    failures: Vec<Failure>,
    /// What to try again when it ends. Nothing inside means everything.
    again: Option<Vec<PathBuf>>,
    pub sight: Option<Sight>,
    /// The files of the one that is running.
    pub list: Option<List>,
    /// The ones that were held when a button was pressed.
    pub keys: Keys,
    /// The numbers to write, which change less often than the drawing.
    pub numbers: Snapshot,
    numbers_at: Option<Instant>,
    /// How many big files have gone at once, to leave room for them.
    pub lanes: usize,
    pub now: Instant,
    pub pace: Pace,
    pub done: Option<Done>,
    /// Files that arrived without something that the drive cannot keep, since the last time that the
    /// person began anything.
    pub stripped: u64,
    /// Whether the person wants to see the files.
    pub is_open: bool,
    pub is_dressing: bool,
    asking_to_stop: bool,
    /// Whether that question comes from closing the window.
    closing_after: bool,
    asking_to_forget: Option<u64>,
    pub same_for_all: bool,
    /// How the new one is called when both stay.
    pub naming: Naming,
    /// The button with the mouse over it, or chosen with the keyboard.
    pub over: Option<Button>,
    /// Since when it waits to close.
    closing: Option<Instant>,
}

impl App {
    pub fn new(store: Option<Store>, verify: bool, looks: Looks) -> Self {
        let old = store.as_ref().and_then(|store| store.unfinished().ok()).unwrap_or_default();
        let mut app = Self {
            store,
            verify,
            looks,
            leaves: true,
            moves: false,
            running: None,
            queue: VecDeque::new(),
            pending: old.into_iter().map(Pending::new).collect(),
            drives: None,
            troubles: Vec::new(),
            failures: Vec::new(),
            again: None,
            sight: None,
            list: None,
            keys: Keys::default(),
            numbers: Snapshot::default(),
            numbers_at: None,
            lanes: 1,
            now: Instant::now(),
            pace: Pace::new(),
            done: None,
            stripped: 0,
            is_open: false,
            is_dressing: false,
            asking_to_stop: false,
            closing_after: false,
            asking_to_forget: None,
            same_for_all: false,
            naming: Naming::default(),
            over: None,
            closing: None,
        };
        app.look_for_drives();
        app
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    /// Whether it is on its way out, and takes nothing else.
    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    /// Whether something is moving on the screen.
    pub fn is_moving(&self) -> bool {
        self.sight.as_ref().is_some_and(|sight| sight.phase == Phase::Copying && !sight.paused)
    }

    /// Whether it is waiting for the answer of the other thread.
    pub fn is_looking(&self) -> bool {
        self.drives.is_some()
    }

    /// Whether what is on the screen gets old by itself.
    pub fn has_clock(&self) -> bool {
        self.is_open || self.done.is_none() && !self.pending.is_empty()
    }

    /// Whether there is something that the person has to see.
    pub fn speaks(&self) -> bool {
        let sight = self.sight.as_ref();
        sight.is_some_and(|it| it.phase == Phase::Waiting || it.question.is_some())
            || self.asking() != Asking::Nothing
            || !self.troubles.is_empty()
            || self.stripped > 0
    }

    /// Whether everything ended without any problem, and there is nothing left to do here.
    pub fn is_settled(&self) -> bool {
        let well = |done: &Done| {
            matches!(done.ending, Ending::Whole | Ending::Unchecked | Ending::Skipped(_))
        };
        !self.is_busy()
            && self.queue.is_empty()
            && self.pending.is_empty()
            && !self.is_dressing
            && !self.speaks()
            && self.troubles().all == 0
            && self.done.as_ref().is_some_and(well)
    }

    pub fn panel(&self) -> Panel<'_> {
        if let Some(sight) = &self.sight
            && let Some(question) = &sight.question
            && !sight.stopping
        {
            return Panel::Question(question);
        }
        match self {
            _ if self.is_dressing => Panel::Looks,
            _ if self.is_open && self.can_open() => Panel::Detail,
            _ => Panel::Nothing,
        }
    }

    /// Whether there are files to talk about.
    pub fn can_open(&self) -> bool {
        self.sight.is_some() || self.done.is_some()
    }

    pub fn asking(&self) -> Asking {
        match self {
            _ if self.asking_to_stop && self.closing_after => Asking::Close,
            _ if self.asking_to_stop => Asking::Stop,
            _ if self.asking_to_forget.is_some() => Asking::Forget,
            _ => Asking::Nothing,
        }
    }

    /// The list of files, if it is on the screen.
    pub fn shown_list(&mut self) -> Option<&mut List> {
        matches!(self.panel(), Panel::Detail).then_some(self.list.as_mut()).flatten()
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

    pub fn is_moving_away(&self) -> bool {
        self.running.as_ref().is_some_and(|(job, _)| job.moves())
    }

    /// The person chose where to copy those, or where to move them.
    pub fn bring(&mut self, sources: Vec<PathBuf>, folder: &Path, moves: bool) {
        if self.closing.is_some() {
            return;
        }
        if !self.is_busy() && !self.troubles.is_empty() {
            // Whoever begins something else has already seen how the last one ended.
            for trouble in mem::take(&mut self.troubles) {
                self.pending.extend(trouble.old.map(Pending::new));
            }
            self.is_open = false;
        }
        if !self.is_busy() {
            self.stripped = 0;
        }
        self.moves = false;
        for wish in wishes(sources, folder, self.verify) {
            self.enqueue(Job::New(Wish { moves, ..wish }));
        }
    }

    fn enqueue(&mut self, job: Job) {
        self.queue.push_back(job);
        self.next();
    }

    fn next(&mut self) {
        if self.is_busy() || self.closing.is_some() {
            return;
        }
        let Some(job) = self.queue.pop_front() else { return };
        let unwanted = Arc::<Unwanted>::default();
        let (root, only) = job.files();
        let mut list = List::new(root, only, Arc::clone(&unwanted));
        if self.is_open {
            list.show();
        }
        self.list = Some(list);
        let running = Running::start(job.clone(), unwanted, self.store.clone());
        self.sight = Some(running.look());
        self.failures = carried(&job).to_vec();
        self.running = Some((job, running));
        self.again = None;
        self.numbers = Snapshot::default();
        self.numbers_at = None;
        self.lanes = 1;
        self.pace = Pace::new();
        self.done = None;
        self.asking_to_forget = None;
        self.same_for_all = false;
    }

    /// Looks at how it goes.
    pub fn tick(&mut self, at: Instant) -> Vec<Effect> {
        self.now = at;
        self.hear_of_drives();
        if let Some(list) = &mut self.list {
            list.hear();
        }
        let Some((job, running)) = &mut self.running else {
            return if self.closing.is_some() { vec![Effect::Exit] } else { Vec::new() };
        };
        let end = running.take_end();
        let sight = running.look();
        if sight.paused || sight.phase != Phase::Copying {
            self.pace.rest();
        } else {
            let (work, _) = work(&sight.now, sight.verifies);
            let now = Reached {
                copied: sight.now.copied_bytes,
                compared: sight.now.compared_bytes,
                work,
                place: sight.now.copied_bytes + settled(&sight.now),
            };
            self.pace.look(at, now);
        }
        if self.numbers_at.is_none_or(|last| at.duration_since(last) >= READABLE) {
            self.numbers = sight.now.clone();
            self.numbers_at = Some(at);
            if let Some(list) = &mut self.list {
                list.count();
            }
        }
        if let Some(list) = &mut self.list {
            list.all_found = sight.now.all_found;
        }
        let big = sight.now.active.iter().filter(|file| is_watched(file)).count();
        self.lanes = self.lanes.max(big.min(2));
        let carried = carried(job);
        if carried.len() + sight.problems.len() != self.failures.len() {
            let new = sight.problems.iter().map(|problem| Failure::from(&**problem));
            self.failures = carried.iter().cloned().chain(new).collect();
        }
        // Whoever asks again for a copy that was waiting is going on with that one.
        self.pending.retain(|pending| Some(pending.old.id) != sight.id);
        let (route, verifies) = (sight.route.clone(), sight.verifies);
        self.sight = Some(sight);
        if let Some(end) = end {
            return self.ended(end, route, verifies);
        }
        if self.closing.is_some_and(|since| at.duration_since(since) > PATIENCE) {
            // What was halfway is found again the next time.
            return vec![Effect::Exit];
        }
        Vec::new()
    }

    fn ended(&mut self, end: End, route: Route, verifies: bool) -> Vec<Effect> {
        let job = self.running.take().map(|(job, _)| job);
        self.sight = None;
        let unwanted = self.list.take().map(|list| list.unwanted.list());
        let taken_out = unwanted.map_or(0, |list| list.len());
        self.asking_to_stop = false;
        self.closing_after = false;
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
        self.done =
            Some(Done { ending, route, last: end.last, verifies, moves, renamed, taken_out, id });
        match (stopped, end.later, self.again.take()) {
            (true, later, _) => {
                self.pending.extend(later.map(Pending::new));
                self.look_for_drives();
            }
            (false, Some(old), Some(among)) => {
                self.queue.push_front(try_again(old, among, failures, more));
            }
            (false, old, _) if !failures.is_empty() => {
                self.troubles.push(Trouble { old, failures, more });
                self.is_open = true;
            }
            _ => {}
        }
        if self.closing.is_some() {
            return vec![Effect::Exit];
        }
        self.next();
        if self.is_busy() { Vec::new() } else { vec![Effect::CallAttention] }
    }

    pub fn press(&mut self, button: Button, at: Instant) -> Vec<Effect> {
        self.now = at;
        let running = self.running.as_ref().map(|(_, running)| running);
        match (button, running) {
            (Button::Menu, _) => return vec![Effect::Menu],
            (Button::Minimize, _) => return vec![Effect::Minimize],
            (Button::Close, None) => return vec![Effect::Exit],
            // Whoever insists while it is stopping does not want to wait.
            (Button::Close, Some(_)) if self.closing.is_some() => return vec![Effect::Exit],
            (Button::Close, Some(_)) => {
                self.asking_to_stop = true;
                self.closing_after = true;
            }
            (Button::ToMove(moves), _) => self.moves = moves,
            (Button::ChooseFiles, _) => return vec![Effect::Choose { folder: false }],
            (Button::ChooseFolder, _) => return vec![Effect::Choose { folder: true }],
            (Button::Pause, Some(running)) => running.pause(),
            (Button::GoOn, Some(running)) => running.go_on(),
            (Button::Stop, Some(_)) => self.asking_to_stop = true,
            (Button::KeepCopying, _) => self.keep_copying(),
            (Button::StopForGood, Some(running)) => {
                running.stop();
                self.leave(at, true);
            }
            (Button::Postpone, Some(running)) => {
                running.postpone();
                self.leave(at, false);
            }
            (Button::Skip, Some(running)) => running.answer(Decision::Skip, self.same_for_all),
            (Button::Replace, Some(running)) => {
                running.answer(Decision::Replace, self.same_for_all);
            }
            (Button::KeepBoth, Some(running)) => {
                running.answer(Decision::KeepBoth(self.naming), self.same_for_all);
            }
            (Button::SameForAll, _) => self.same_for_all ^= true,
            (Button::OpenFolder, _) => {
                let folder = self.done.as_ref().map(|done| done.route.folder.clone());
                return folder.map(Effect::Open).into_iter().collect();
            }
            (Button::Detail, _) => {
                self.is_open ^= self.can_open();
                if let Some(list) = self.list.as_mut().filter(|_| self.is_open) {
                    list.show();
                }
            }
            (Button::Retry(index), _) => self.retry(index),
            (Button::RetryAll, _) => self.retry_all(),
            (Button::CopyList, _) => return vec![Effect::CopyText(self.list())],
            (Button::Pending, None) => {
                for trouble in mem::take(&mut self.troubles) {
                    self.pending.extend(trouble.old.map(Pending::new));
                }
                self.done = None;
                self.is_open = false;
                self.look_for_drives();
            }
            (Button::PickUp(index), _) if index < self.pending.len() => {
                let pending = self.pending.remove(index);
                self.enqueue(pending.old.into());
            }
            (Button::PickUpAll, _) => {
                let (here, gone): (Vec<_>, Vec<_>) = mem::take(&mut self.pending)
                    .into_iter()
                    .partition(|pending| pending.is_here != Some(false));
                self.pending = gone;
                here.into_iter().for_each(|pending| self.enqueue(pending.old.into()));
            }
            (Button::Forget(index), _) => {
                self.asking_to_forget = self.pending.get(index).map(|pending| pending.old.id);
            }
            (Button::KeepPending, _) => self.asking_to_forget = None,
            (Button::ForgetForGood, _) => self.forget(),
            (Button::Shade(shade), _) => {
                self.looks.shade = shade;
                return vec![Effect::Wear(self.looks)];
            }
            (Button::Edge(edge), _) => {
                self.looks.bare = !edge;
                return vec![Effect::Wear(self.looks)];
            }
            (Button::Accent(accent), _) => {
                self.looks.accent = accent;
                return vec![Effect::Wear(self.looks)];
            }
            (Button::LooksReady, _) => self.is_dressing = false,
            _ => self.press_list(button, at),
        }
        // The answer has to be seen at once.
        self.sight = self.running.as_ref().map(|(_, running)| running.look());
        Vec::new()
    }

    fn press_list(&mut self, button: Button, at: Instant) {
        let keys = self.keys;
        let Some(list) = self.shown_list() else { return };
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

    /// After asking the copy to end. If the window was closing, those in the queue do not begin.
    fn leave(&mut self, at: Instant, forget: bool) {
        self.asking_to_stop = false;
        if mem::take(&mut self.closing_after) {
            self.leave_queue(forget);
            self.closing = Some(at);
        }
    }

    pub fn keep_copying(&mut self) {
        self.asking_to_stop = false;
        self.closing_after = false;
    }

    /// The computer is shutting down. It says whether everything is already stopped.
    pub fn shut_down(&mut self, at: Instant) -> bool {
        if let (Some((_, running)), None) = (&self.running, self.closing) {
            running.postpone();
            self.closing = Some(at);
            self.leave_queue(false);
        }
        !self.is_busy() || self.tick(at).contains(&Effect::Exit)
    }

    /// Those that did not begin are written down too, or forgotten.
    fn leave_queue(&mut self, forget: bool) {
        for job in self.queue.drain(..) {
            if let (false, Some(store)) = (forget, &self.store) {
                let _ = job.keep(store, &Unwanted::default());
            }
        }
    }

    fn retry(&mut self, index: usize) {
        let mut before = 0;
        for place in 0..self.troubles.len() {
            let trouble = &self.troubles[place];
            let end = before + trouble.failures.len();
            if index < end {
                let relative = trouble.failures[index - before].relative.clone();
                if let (Some(relative), Some(_)) = (relative, &trouble.old) {
                    let Trouble { old, failures, more } = self.troubles.remove(place);
                    let job = old.map(|old| try_again(old, vec![relative], failures, more));
                    job.into_iter().for_each(|job| self.enqueue(job));
                }
                return;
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
    }

    fn retry_all(&mut self) {
        if self.is_busy() && !self.failures.is_empty() {
            self.again = Some(Vec::new());
        }
        let (some, none): (Vec<_>, Vec<_>) =
            mem::take(&mut self.troubles).into_iter().partition(|trouble| trouble.old.is_some());
        self.troubles = none;
        for old in some.into_iter().filter_map(|trouble| trouble.old) {
            self.enqueue(old.into());
        }
        // What cannot be tried again was already seen.
        self.troubles.clear();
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
            self.troubles.push(Trouble { old: None, failures, more: 0 });
            self.is_open = true;
            return;
        }
        self.pending.remove(place);
        if self.done.as_ref().is_some_and(|done| done.id == Some(id)) {
            self.done = None;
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

    /// Every problem, to paste somewhere else.
    fn list(&self) -> String {
        let troubles = self.troubles();
        let mut text = String::new();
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

/// Whether it is worth showing how far it is, and not only its name.
pub fn is_watched(file: &fiu_core::copy::Active) -> bool {
    file.size >= BIG && file.doing != fiu_core::copy::Doing::Waiting
}

fn carried(job: &Job) -> &[Failure] {
    match job {
        Job::Resume(again) => &again.carried,
        Job::New(_) => &[],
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
/// going to be checked, so that the percentage and the time left count both.
pub fn work(now: &Snapshot, verifies: bool) -> (u64, u64) {
    let done =
        if verifies { (now.copied_bytes + now.compared_bytes) / 2 } else { now.copied_bytes };
    (done, now.found_bytes.saturating_sub(settled(now)))
}

/// How much is copied and how much is finished, from 0 to 1.
pub fn parts(now: &Snapshot, verifies: bool) -> (f32, f32) {
    if now.found_bytes == 0 {
        // Empty files and empty folders weigh nothing.
        let done = if now.all_found { 1.0 } else { 0.0 };
        return (done, done);
    }
    let part =
        |bytes: u64| ((bytes + settled(now)) as f64 / now.found_bytes as f64).min(1.0) as f32;
    let finished = if verifies { now.compared_bytes } else { now.published_bytes };
    // A file that arrives counts whole, even if part of it was already there.
    (part(now.copied_bytes), part(finished.min(now.copied_bytes)))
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
                wishes.push(Wish { source, destination, only: None, moves: false, verify });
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
            self.app.press(button, Instant::now())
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
        matches!(app.panel(), Panel::Question(_))
    }

    #[track_caller]
    fn assert_ended(app: &App, ending: Ending) {
        assert_eq!(app.done.as_ref().map(|done| done.ending), Some(ending));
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
        assert_eq!(parts(&scene.app.done.as_ref().unwrap().last, true), (1.0, 1.0));
        let [Effect::Open(folder)] = &scene.press(Button::OpenFolder)[..] else { panic!() };
        assert!(folder.ends_with("backup") && folder.is_dir(), "{folder:?}");
        assert_eq!(scene.press(Button::Close), [Effect::Exit]);
    }

    #[test]
    fn moving_takes_the_originals_away_and_only_lasts_once() {
        let mut scene = Scene::new();
        scene.press(Button::ToMove(true));
        assert!(scene.app.moves);
        let sources = ["photos", "loose.txt"].map(|name| scene.folder.join(name)).to_vec();
        scene.app.bring(sources, &scene.folder.join("backup"), true);
        assert!(!scene.app.moves, "the next one is a copy again");
        assert!(scene.app.is_moving_away());
        scene.until(|app| !app.is_busy());
        let done = scene.app.done.as_ref().unwrap();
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
        assert!(scene.app.troubles().all > 0);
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
            assert!(scene.app.same_for_all);
            scene.press(button);
            // The one inside `trip` arrives the first time, and from then on it exists too.
            scene.until(|app| !app.is_busy());
            assert_eq!(scene.app.troubles().all, 0, "{button:?}");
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
        assert_eq!(scene.app.asking(), Asking::Close, "it does not close without asking");
        assert_eq!(scene.press(Button::KeepCopying), []);
        assert_eq!(scene.app.asking(), Asking::Nothing);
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
        assert_eq!(scene.app.asking(), Asking::Forget);
        scene.press(Button::KeepPending);
        assert_eq!(scene.app.pending.len(), 1);
        scene.press(Button::Forget(0));
        scene.press(Button::ForgetForGood);
        assert!(scene.app.pending.is_empty() && scene.app.done.is_none());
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
        let last = &scene.app.done.as_ref().unwrap().last;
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
        assert!(matches!(scene.app.panel(), Panel::Nothing));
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
        assert!(matches!(scene.app.panel(), Panel::Detail));
        assert_eq!(scene.app.troubles().retry_all, Retry::Now);
        let [Effect::CopyText(list)] = &scene.press(Button::CopyList)[..] else { panic!() };
        assert!(list.contains("1.jpg\t"), "{list}");
        drop(busy);
        scene.press(Button::RetryAll);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert_eq!(scene.app.troubles().all, 0);
    }

    #[test]
    fn one_file_can_be_tried_again_without_forgetting_the_others() {
        let mut scene = Scene::new();
        let hold = |name| fs::File::options().append(true).open(scene.folder.join(name)).unwrap();
        let (first, second) = (hold("photos/1.jpg"), hold("photos/2.jpg"));
        scene.drop_on_backup(&["photos"]);
        scene.until(|app| !app.is_busy());
        let find = |app: &App, name: &str| {
            app.troubles().list.iter().position(|(it, _)| it.path.ends_with(name)).unwrap()
        };
        drop(first);
        let index = find(&scene.app, "1.jpg");
        scene.press(Button::Retry(index));
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::WithTrouble);
        assert_eq!(scene.app.troubles().all, 1, "the other one is still there");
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
        scene.until(|app| is_asking(app) && app.troubles().all == 1);
        drop(busy);
        assert_eq!(scene.app.troubles().list[0].1, Retry::Now);
        scene.press(Button::Retry(0));
        assert_eq!(scene.app.troubles().list[0].1, Retry::AtTheEnd);
        scene.press(Button::Skip);
        scene.until(|app| !app.is_busy());
        assert_eq!(scene.app.troubles().all, 0);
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
        scene.until(|app| app.list.as_ref().is_none_or(|list| !list.is_reading()));
        if scene.app.is_busy() {
            let trip = row_of(&mut scene.app, "trip");
            scene.press(Button::TakeOut(trip));
        }
        scene.until(|app| !app.is_busy());
        let done = scene.app.done.as_ref().unwrap();
        assert!(held.exists() && matches!(done.ending, Ending::Whole), "{:?}", done.ending);
        assert!(done.taken_out <= 1);
    }

    #[test]
    fn a_file_is_taken_out_while_it_asks_about_another() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("loose 2.txt"), "loose 2").unwrap();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        fs::write(scene.folder.join("backup/loose 2.txt"), "mine").unwrap();
        scene.drop_on_backup(&["loose.txt", "loose 2.txt", "photos"]);
        scene.until(is_asking);
        let list = scene.app.list.as_mut().unwrap();
        list.show();
        scene.until(|app| !app.list.as_ref().unwrap().is_reading());
        // The one that waits behind that question, and the folder that is already there.
        let list = scene.app.list.as_mut().unwrap();
        let place = |list: &List, name: &str| {
            list.rows.iter().position(|row| row.path() == Some(Path::new(name))).unwrap()
        };
        let other = place(list, "loose 2.txt");
        list.take_out(other);
        assert_eq!(list.unwanted.list(), [Path::new("loose 2.txt")]);
        scene.press(Button::Replace);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert_eq!(scene.app.done.as_ref().unwrap().taken_out, 1);
        assert_eq!(scene.reads("loose.txt"), "loose.txt".repeat(1000));
        assert_eq!(scene.reads("loose 2.txt"), "mine");
        assert_eq!(fs::read_to_string(scene.folder.join("loose 2.txt")).unwrap(), "loose 2");
        assert!(Scene::store(&scene.folder).unfinished().unwrap().is_empty());
    }

    #[test]
    fn copying_something_onto_itself_is_explained() {
        let mut scene = Scene::new();
        let sources = vec![scene.folder.join("loose.txt")];
        let folder = scene.folder.path().to_owned();
        scene.app.bring(sources, &folder, false);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::WithTrouble);
        assert_eq!(scene.app.troubles().retry_all, Retry::No);
        // Beginning something else is enough to put it away.
        scene.drop_on_backup(&["photos"]);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert!(matches!(scene.app.panel(), Panel::Nothing));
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
