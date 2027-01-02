//! Takes one copy from beginning to end in the background. The window looks at it whenever it
//! likes, and the copy never waits for the window, except to know what to do with a file that
//! already exists.

use crate::list::Root;
use crate::{picture, words};
use fiu_core::awake::Awake;
use fiu_core::checkpoint::Unattended;
use fiu_core::control::Control;
use fiu_core::copy::audit::{self, Extra, Findings};
use fiu_core::copy::{
    Clash, Decision, Judge, Naming, Problem, Progress, Request, Side, Snapshot, Stage, Summary,
    Unwanted, Verify, copy,
};
use fiu_core::journal::Order;
use fiu_core::operation::{Operation, Ran, Store, Unfinished, Wanted, is_running};
use fiu_core::volume::{self, Place};
use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

/// How many files at once between two drives that do not mind.
const MANY: usize = 8;

/// What somebody asked to copy.
#[derive(Clone, Debug, PartialEq)]
pub struct Wish {
    pub source: PathBuf,
    pub destination: PathBuf,
    /// Only these, out of what is inside the source.
    pub only: Option<Vec<OsString>>,
    /// The originals go away at the end.
    pub moves: bool,
    pub verify: bool,
    /// Leave a list with the sum of every file.
    pub sums: bool,
}

#[derive(Clone, Debug)]
pub enum Job {
    New(Wish),
    Resume(Box<Again>),
    Audit(Audit),
}

/// A folder to check against a list of sums, or to make the list of. It only reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Audit {
    pub folder: PathBuf,
    /// `None` to make it.
    pub list: Option<PathBuf>,
}

impl Audit {
    /// The files of a list are where it is, unless somebody says otherwise.
    pub fn of_list(list: &Path) -> Self {
        let folder = list.parent().unwrap_or(list).to_owned();
        Self { folder, list: Some(list.to_owned()) }
    }

    pub fn checks(&self) -> bool {
        self.list.is_some()
    }
}

/// What it found.
#[derive(Debug, Default)]
pub struct Audited {
    pub findings: Findings,
    /// How many lines of the list could not be understood.
    pub strange: u64,
    /// What the list does not name.
    pub extra: Vec<Extra>,
    pub extras: u64,
    /// The list that was made.
    pub list: Option<PathBuf>,
    /// What the list is about, out of its folder.
    pub inside: PathBuf,
}

impl Audited {
    /// Files that are not as the list says, or that are not in it, and lines that say nothing.
    pub fn wrong(&self) -> u64 {
        let Findings { changed, missing, unknown, .. } = self.findings;
        changed + missing + unknown + self.strange
    }

    /// Of the ones that had to be read.
    pub fn files(&self) -> u64 {
        self.findings.good + self.wrong() - self.strange
    }
}

/// A copy that already began.
#[derive(Clone, Debug)]
pub struct Again {
    pub old: Unfinished,
    /// Out of what is missing, only these. `None` for everything.
    pub among: Option<Vec<PathBuf>>,
    /// What failed before and nobody asked to try now.
    pub carried: Vec<Failure>,
    /// Others like those, that did not fit in any list.
    pub more: u64,
}

impl From<Unfinished> for Job {
    fn from(old: Unfinished) -> Self {
        Self::Resume(Box::new(Again { old, among: None, carried: Vec::new(), more: 0 }))
    }
}

/// A file that was not copied, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub path: String,
    pub why: String,
    /// To be able to ask for it again.
    pub relative: Option<PathBuf>,
}

impl From<&Problem> for Failure {
    fn from(problem: &Problem) -> Self {
        Self {
            path: problem.path.display().to_string(),
            why: words::trouble::why(&problem.trouble),
            relative: problem.relative.clone(),
        }
    }
}

impl Job {
    pub fn route(&self) -> Route {
        match self {
            Self::New(wish) => {
                Route::of(&wish.source, "", &wish.destination, "", wish.only.as_deref())
            }
            Self::Resume(again) => Route::of_order(&again.old.order),
            Self::Audit(audit) => Route::of_audit(audit, "", Path::new("")),
        }
    }

    pub fn audit(&self) -> Option<&Audit> {
        if let Self::Audit(audit) = self { Some(audit) } else { None }
    }

    pub fn moves(&self) -> bool {
        match self {
            Self::New(wish) => wish.moves,
            Self::Resume(again) => again.old.order.moves,
            Self::Audit(_) => false,
        }
    }

    pub fn verifies(&self) -> bool {
        match self {
            Self::New(wish) => wish.verify || wish.moves,
            Self::Resume(again) => again.old.order.verify == Verify::Blake3,
            Self::Audit(_) => false,
        }
    }

    /// Writes it down for another day, with what was taken out of it.
    pub fn keep(&self, store: &Store, unwanted: &Unwanted) -> io::Result<()> {
        match self {
            Self::New(wish) => begin(store, wish).map(|operation| operation.note(unwanted)),
            Self::Resume(again) => store.note(again.old.id, unwanted),
            // Nothing is lost: it can be asked for again.
            Self::Audit(_) => Ok(()),
        }
    }

    /// Where they go.
    pub fn destination(&self) -> Root {
        match self {
            Self::New(wish) => Root::Path(wish.destination.clone()),
            Self::Resume(again) => Root::Place(Box::new(again.old.order.destination.clone())),
            Self::Audit(audit) => Root::Path(audit.folder.clone()),
        }
    }

    /// Where the files are, and which ones if they are not all.
    pub fn files(&self) -> (Root, Option<Vec<OsString>>) {
        match self {
            Self::New(wish) => (Root::Path(wish.source.clone()), wish.only.clone()),
            Self::Resume(again) => {
                let Order { source, only, .. } = &again.old.order;
                (Root::Place(Box::new(source.clone())), only.clone())
            }
            Self::Audit(audit) => (Root::Path(audit.folder.clone()), None),
        }
    }
}

/// Where it comes from and where it goes, as a person would say it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Route {
    pub from: String,
    /// Empty if nothing goes anywhere.
    pub to: String,
    /// The folder that receives it.
    pub folder: PathBuf,
}

impl Route {
    pub fn of_order(order: &Order) -> Self {
        let (from, to) = (&order.source, &order.destination);
        let [from_label, to_label] = [from, to].map(|place| place.label.to_string_lossy());
        Self::of(&from.shown, &from_label, &to.shown, &to_label, order.only.as_deref())
    }

    /// `inside` is what the list is about, out of that folder.
    fn of_audit(audit: &Audit, label: &str, inside: &Path) -> Self {
        let from = name(&audit.folder.join(inside), label);
        Self { from, to: String::new(), folder: audit.folder.clone() }
    }

    /// On one line.
    pub fn shown(&self) -> String {
        if self.to.is_empty() {
            self.from.clone()
        } else {
            format!("{} → {}", self.from, self.to)
        }
    }

    fn of(
        source: &Path,
        from_label: &str,
        destination: &Path,
        to_label: &str,
        only: Option<&[OsString]>,
    ) -> Self {
        let from = name(source, from_label);
        let (from, folder) = match only {
            Some([name]) => (name.to_string_lossy().into_owned(), destination),
            Some(only) => (words::items(only.len(), &from), destination),
            None => (from, destination.parent().unwrap_or(destination)),
        };
        Self { from, to: name(folder, to_label), folder: folder.to_owned() }
    }
}

/// `Videos`, `Backup (E:)` or `E:`.
fn name(path: &Path, label: &str) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => {
            let drive = path.to_string_lossy();
            let drive = drive.trim_end_matches('\\');
            if label.is_empty() { drive.to_owned() } else { format!("{label} ({drive})") }
        }
    }
}

/// A file that arrives where there is another one.
#[derive(Clone, Debug)]
pub struct Question {
    pub name: String,
    pub arriving: Found,
    pub there: Found,
    /// How the new one would be called in each of the ways of naming.
    pub names: [Option<String>; Naming::ALL.len()],
}

impl Question {
    /// Whether the one that arrives is newer or older, and how many seconds. Some drives only write
    /// down even seconds, so less than that is nothing.
    pub fn age(&self) -> Option<(bool, u64)> {
        let (arriving, there) = (self.arriving.modified?, self.there.modified?);
        let (newer, apart) = match arriving.duration_since(there) {
            Ok(apart) => (true, apart),
            Err(error) => (false, error.duration()),
        };
        (apart > Duration::from_secs(2)).then_some((newer, apart.as_secs()))
    }

    /// Whether it is bigger or smaller, and how many bytes.
    pub fn weight(&self) -> Option<(bool, u64)> {
        let (arriving, there) = (self.arriving.size, self.there.size);
        (arriving != there).then_some((arriving > there, arriving.abs_diff(there)))
    }
}

/// What helps to decide about one of the two.
#[derive(Clone, Debug)]
pub struct Found {
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub picture: picture::Later,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Copying,
    /// A drive is not here.
    Waiting,
}

#[derive(Debug, Default)]
pub struct End {
    /// `None` if it could not even begin.
    pub summary: Option<Summary>,
    /// Why it could not begin, or why it cannot be picked up later.
    pub trouble: Option<String>,
    /// It can be picked up later.
    pub later: Option<Unfinished>,
    /// How far it got.
    pub last: Snapshot,
    /// If it was not a copy.
    pub audited: Option<Audited>,
}

struct Inside {
    id: Option<u64>,
    phase: Phase,
    route: Route,
    verifies: bool,
    progress: Arc<Progress>,
    question: Option<Question>,
    answer: Option<Option<Decision>>,
    /// What to do with all the others that already exist.
    always: Option<Decision>,
    forget: bool,
    /// Whether what is missing is written down somewhere.
    can_wait: bool,
    end: Option<End>,
}

pub struct Running {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    control: Control,
    unwanted: Arc<Unwanted>,
    inside: Mutex<Inside>,
    answered: Condvar,
}

/// What the window needs to know at one moment.
pub struct Sight {
    /// The number of its journal.
    pub id: Option<u64>,
    pub phase: Phase,
    pub route: Route,
    pub verifies: bool,
    pub paused: bool,
    pub stopping: bool,
    /// It stops only for now.
    pub postponing: bool,
    /// Whether it can be left for later.
    pub can_wait: bool,
    pub now: Snapshot,
    pub problems: Vec<Arc<Problem>>,
    pub question: Option<Question>,
}

impl Running {
    pub fn start(job: Job, unwanted: Arc<Unwanted>, store: Option<Store>) -> Self {
        let shared = Arc::new(Shared {
            control: Control::new(),
            unwanted,
            inside: Mutex::new(Inside {
                id: None,
                phase: Phase::Starting,
                route: job.route(),
                verifies: job.verifies(),
                progress: Arc::default(),
                question: None,
                answer: None,
                always: None,
                forget: false,
                can_wait: false,
                end: None,
            }),
            answered: Condvar::new(),
        });
        let worker = shared.clone();
        let thread = thread::spawn(move || {
            let end = worker.work(job, store.as_ref());
            worker.inside().end = Some(end);
        });
        Self { shared, thread: Some(thread) }
    }

    pub fn look(&self) -> Sight {
        let control = &self.shared.control;
        let inside = self.shared.inside();
        Sight {
            id: inside.id,
            phase: inside.phase,
            route: inside.route.clone(),
            verifies: inside.verifies,
            paused: control.is_paused(),
            stopping: control.is_cancelled(),
            postponing: control.is_postponed(),
            can_wait: inside.can_wait,
            now: inside.progress.look(),
            problems: inside.progress.problems(),
            question: inside.question.clone(),
        }
    }

    pub fn pause(&self) {
        self.shared.control.pause();
    }

    pub fn go_on(&self) {
        self.shared.control.go_on();
    }

    /// Ends as soon as it can. What arrived stays, and the rest is forgotten.
    pub fn stop(&self) {
        self.shared.inside().forget = true;
        self.shared.control.cancel();
        self.shared.answered.notify_all();
    }

    /// Ends as soon as it can, and lets the drives go. The rest is kept, even in the middle of a file.
    pub fn postpone(&self) {
        self.shared.control.postpone();
        self.shared.answered.notify_all();
    }

    pub fn answer(&self, decision: Decision, always: bool) {
        let mut inside = self.shared.inside();
        if inside.question.is_some() {
            inside.answer = Some(Some(decision));
            inside.always = always.then_some(decision);
            self.shared.answered.notify_all();
        }
    }

    /// The result, only once.
    pub fn take_end(&mut self) -> Option<End> {
        if let Some(end) = self.shared.inside().end.take() {
            return Some(end);
        }
        // It must always leave a result. If it broke, the window cannot wait for it forever.
        if !self.thread.as_ref()?.is_finished() {
            return None;
        }
        self.thread
            .take()?
            .join()
            .err()
            .map(|_| End { trouble: Some(words::broke().into()), ..End::default() })
    }
}

fn is_nimble(path: &Path) -> bool {
    Place::of(path).ok().and_then(|place| place.find()).is_some_and(|it| volume::is_nimble(&it))
}

fn begin(store: &Store, wish: &Wish) -> io::Result<Operation> {
    let many = is_nimble(&wish.source) && is_nimble(&wish.destination);
    let mut operation = store.begin(&Wanted {
        source: &wish.source,
        destination: &wish.destination,
        only: wish.only.clone(),
        moves: wish.moves,
        verify: if wish.verify { Verify::Blake3 } else { Verify::None },
        jobs: if many { MANY } else { 1 },
    })?;
    operation.lists(wish.sums);
    Ok(operation)
}

impl Shared {
    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.inside.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self, job: Job, store: Option<&Store>) -> End {
        let missing = || io::Error::other("there is no folder for this person's data");
        let begun = match (&job, store) {
            (Job::Audit(audit), _) => return self.audit(audit),
            (_, None) => Err(missing()),
            (Job::New(wish), Some(store)) => begin(store, wish),
            (Job::Resume(again), Some(store)) => store.resume(again.old.id),
        };
        match (begun, store, job) {
            (Ok(operation), Some(store), job) => {
                let among = match job {
                    Job::Resume(again) => again.among,
                    Job::New(_) | Job::Audit(_) => None,
                };
                self.finish(operation, store, among.as_deref())
            }
            (Err(error), _, _) if is_running(&error) => self.failed(words::already_running()),
            // Nothing is deleted without writing down what was done.
            (Err(error), _, Job::New(wish)) if wish.moves => {
                self.failed(&words::trouble::system(&error))
            }
            // Without a journal it can be copied all the same. If the paths are wrong, the engine
            // explains it better.
            (Err(_), _, Job::New(wish)) => self.without_journal(&wish),
            (Err(error), _, _) => self.failed(&words::trouble::system(&error)),
            (Ok(_), None, _) => self.failed(words::broke()),
        }
    }

    fn failed(&self, why: &str) -> End {
        End { trouble: Some(why.into()), last: self.last(), ..End::default() }
    }

    /// Checks a folder, or makes its list.
    fn audit(&self, audit: &Audit) -> End {
        let _awake = Awake::new();
        let progress = self.inside().progress.clone();
        self.inside().phase = Phase::Copying;
        let result = self.look_into(audit, &progress);
        let last = progress.look();
        match result {
            Ok(audited) => End { audited: Some(audited), last, ..End::default() },
            Err(_) if self.control.is_cancelled() => End { last, ..End::default() },
            Err(error) => {
                let trouble = Some(words::trouble::audit(&error, audit.checks()));
                End { trouble, last, ..End::default() }
            }
        }
    }

    fn look_into(&self, audit: &Audit, progress: &Progress) -> io::Result<Audited> {
        let folder = &audit.folder;
        let label = Place::of(folder).map(|place| place.label).unwrap_or_default();
        let called = |inside: &Path| {
            self.inside().route = Route::of_audit(audit, &label.to_string_lossy(), inside);
        };
        called(Path::new(""));
        let jobs = if is_nimble(folder) { MANY } else { 1 };
        let request = Request { jobs, ..Request::new(folder, folder, &self.control, progress) };
        let Some(list) = &audit.list else {
            let list = audit::usual_list(&request)?;
            let made = audit::make(&Request { destination: &list, ..request })?;
            return Ok(Audited { findings: made.findings, list: made.list, ..Audited::default() });
        };
        let request = Request { destination: list, ..request };
        let inside = audit::peek(&request)?.inside;
        called(&inside);
        let audit::Checked { findings, strange, extra, extras } = audit::check(&request)?;
        let strange = strange.len() as u64;
        Ok(Audited { findings, strange, extra, extras, list: None, inside })
    }

    fn last(&self) -> Snapshot {
        self.inside().progress.look()
    }

    fn without_journal(&self, wish: &Wish) -> End {
        let _awake = Awake::new();
        let progress = self.inside().progress.clone();
        self.inside().phase = Phase::Copying;
        let summary = copy(&Request {
            verify: if wish.verify { Verify::Blake3 } else { Verify::None },
            only: wish.only.as_deref(),
            judge: Some(self),
            unwanted: Some(&self.unwanted),
            ..Request::new(&wish.source, &wish.destination, &self.control, &progress)
        });
        // The sums are kept in the journal, and it is asked for too seldom to do it in two ways.
        let trouble = wish.sums.then(|| words::trouble::stage(Stage::WritingList).into());
        End { summary: Some(summary), trouble, last: progress.look(), ..End::default() }
    }

    /// Runs it to the end. If a drive goes away, it waits for that same drive.
    fn finish(&self, operation: Operation, store: &Store, among: Option<&[PathBuf]>) -> End {
        let old =
            Unfinished { id: operation.id(), order: operation.order().clone(), reached: None };
        {
            let mut inside = self.inside();
            inside.route = Route::of_order(&old.order);
            inside.can_wait = true;
            inside.id = Some(old.id);
        }
        let mut operation = Some(operation);
        let mut end = End { later: Some(old.clone()), last: self.last(), ..End::default() };
        while let Some(now) = operation.take() {
            let progress = Arc::<Progress>::default();
            {
                let mut inside = self.inside();
                // The journal may have changed since the window offered to resume this copy.
                inside.verifies = now.order().verify == Verify::Blake3;
                inside.progress = progress.clone();
                inside.phase = Phase::Copying;
            }
            let unwanted = Some(&*self.unwanted);
            let side = match now.run_among(
                among,
                unwanted,
                &self.control,
                &progress,
                Some(self),
                &Unattended,
            ) {
                Ran::Finished(summary) => {
                    return End { summary: Some(summary), last: progress.look(), ..End::default() };
                }
                Ran::Halfway(summary, trouble) => {
                    let (lost, silent) = (summary.lost, summary.silent);
                    end.last = progress.look();
                    end.summary = Some(summary);
                    end.trouble = trouble
                        .map(|error| words::trouble::system(&error))
                        .or_else(|| silent.map(|_| words::stopped_answering().into()));
                    match lost {
                        Some(side) if !self.control.is_cancelled() => side,
                        _ => break,
                    }
                }
                Ran::Missing(side) => side,
            };
            self.inside().phase = Phase::Waiting;
            let place =
                if side == Side::Source { &old.order.source } else { &old.order.destination };
            while place.find().is_none() && !self.control.is_cancelled() {
                thread::sleep(Duration::from_millis(500));
            }
            if self.control.may_go_on() {
                match store.resume(old.id) {
                    Ok(again) => operation = Some(again),
                    Err(error) => end.trouble = Some(words::trouble::system(&error)),
                }
            }
        }
        if self.inside().forget && store.forget(old.id).is_ok() {
            end.later = None;
        } else {
            // It may have been said while the drive was not here.
            let _ = store.note(old.id, &self.unwanted);
            // With how far it got.
            let all = store.unfinished().unwrap_or_default();
            end.later = all.into_iter().find(|it| it.id == old.id).or(end.later);
        }
        end
    }
}

impl Judge for Shared {
    fn decide(&self, clash: &Clash) -> Option<Decision> {
        let mut inside = self.inside();
        if let Some(decision) = inside.always {
            return Some(decision);
        }
        // Asking the drives takes a while, and the window looks in here all the time.
        drop(inside);
        let side = |path: &Path, metadata: &Metadata| {
            let (picture, maker) = picture::of(path, metadata);
            let modified = metadata.modified().ok();
            (Found { size: metadata.len(), modified, picture }, maker)
        };
        let (arriving, one) = side(clash.source, clash.arriving);
        let (there, other) = side(clash.path, clash.there);
        let text = |name: OsString| name.to_string_lossy().into_owned();
        let question = Question {
            name: text(clash.path.file_name().unwrap_or_default().to_owned()),
            arriving,
            there,
            names: Naming::ALL.map(|naming| (clash.free_name)(naming).map(text)),
        };
        inside = self.inside();
        inside.answer = None;
        inside.question = Some(question);
        // `stop` does not hold the lock while it notifies, so it could go by unnoticed.
        let answer = loop {
            if self.control.is_cancelled() {
                break None;
            }
            if let Some(answer) = inside.answer.take() {
                break answer;
            }
            inside = self
                .answered
                .wait_timeout(inside, Duration::from_millis(500))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        inside.question = None;
        drop(inside);
        // Before anything happens to the files: nobody may still have them open.
        drop((one, other));
        answer
    }
}
