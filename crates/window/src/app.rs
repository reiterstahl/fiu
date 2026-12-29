//! What the window is doing and what each click means. It never talks to Windows about windows: it
//! returns what it needs, and so it can be tested without a screen.

use crate::pace::{Pace, Reached};
use crate::runner::{End, Job, Phase, Question, Route, Running, Sight, Wish};
use crate::words;
use fiu_core::copy::{Decision, Problem, Snapshot, Summary};
use fiu_core::operation::Store;
use fiu_core::volume::Place;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often the numbers change. Faster than this nobody can read them.
const READABLE: Duration = Duration::from_millis(200);
/// How long a copy may take to stop before the window closes anyway.
const PATIENCE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Menu,
    Minimize,
    Close,
    ChooseFiles,
    ChooseFolder,
    Pause,
    GoOn,
    Stop,
    OpenFolder,
    Skip,
    Replace,
    KeepBoth,
    SameForAll,
    StopForGood,
    ForLater,
    KeepCopying,
    Retry,
    CopyList,
    Fine,
    PickUp,
    Forget,
}

/// What the window has to do for it.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Ask for files, or for a folder, to copy.
    Choose {
        folder: bool,
    },
    /// Ask where to copy those.
    AskDestination(Vec<PathBuf>),
    Menu,
    Minimize,
    Open(PathBuf),
    CopyText(String),
    /// Everything ended while the person may be looking somewhere else.
    CallAttention,
    Exit,
}

/// A copy that ended with something to say.
pub struct Trouble {
    pub job: Option<Job>,
    pub lines: Vec<(String, String)>,
    /// Problems that did not fit in the list.
    pub more: u64,
}

pub enum Panel<'a> {
    Nothing,
    Stop,
    Question(&'a Question),
    Troubles,
    Offer(Route),
}

/// How the last one ended, while there is nothing else to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Whole,
    Unchecked,
    /// So many stayed as they were because the person said so.
    Skipped(u64),
    Stopped,
    WithTrouble,
}

pub struct Done {
    pub ending: Ending,
    pub route: Route,
    pub last: Snapshot,
    pub verifies: bool,
}

pub struct App {
    store: Option<Store>,
    pub verify: bool,
    running: Option<(Job, Running)>,
    pub queue: VecDeque<Job>,
    /// Copies of other days that were left halfway.
    offers: VecDeque<Job>,
    pub troubles: Vec<Trouble>,
    pub sight: Option<Sight>,
    /// The numbers to write, which change less often than the drawing.
    pub numbers: Snapshot,
    numbers_at: Option<Instant>,
    pub pace: Pace,
    pub done: Option<Done>,
    pub asking_to_stop: bool,
    pub same_for_all: bool,
    /// Whether the question about stopping comes from closing the window.
    closing_after: bool,
    /// Since when it waits to close.
    closing: Option<Instant>,
}

impl App {
    pub fn new(store: Option<Store>, verify: bool) -> Self {
        let offers = store.as_ref().and_then(|store| store.unfinished().ok()).unwrap_or_default();
        Self {
            store,
            verify,
            running: None,
            queue: VecDeque::new(),
            offers: offers.into_iter().map(|old| Job::Resume(old.into())).collect(),
            troubles: Vec::new(),
            sight: None,
            numbers: Snapshot::default(),
            numbers_at: None,
            pace: Pace::new(),
            done: None,
            asking_to_stop: false,
            same_for_all: false,
            closing_after: false,
            closing: None,
        }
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

    pub fn panel(&self) -> Panel<'_> {
        if self.asking_to_stop && self.is_busy() {
            return Panel::Stop;
        }
        if let Some(sight) = &self.sight {
            return match &sight.question {
                Some(question) if !sight.stopping => Panel::Question(question),
                _ => Panel::Nothing,
            };
        }
        match self.offers.front() {
            _ if !self.troubles.is_empty() => Panel::Troubles,
            Some(offer) => Panel::Offer(offer.route()),
            None => Panel::Nothing,
        }
    }

    pub fn can_retry(&self) -> bool {
        self.troubles.iter().any(|trouble| trouble.job.is_some())
    }

    /// The person chose where to copy those.
    pub fn copy(&mut self, sources: Vec<PathBuf>, folder: &Path) {
        if self.closing.is_some() {
            return;
        }
        for wish in wishes(sources, folder, self.verify) {
            self.enqueue(Job::New(wish));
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
        let running = Running::start(job.clone(), self.store.clone());
        self.sight = Some(running.look());
        self.running = Some((job, running));
        self.numbers = Snapshot::default();
        self.numbers_at = None;
        self.pace = Pace::new();
        self.done = None;
        self.same_for_all = false;
    }

    /// Looks at how it goes.
    pub fn tick(&mut self, at: Instant) -> Vec<Effect> {
        let Some((_, running)) = &mut self.running else {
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
        }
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
        self.running = None;
        self.sight = None;
        self.asking_to_stop = false;
        let stopped = end.summary.as_ref().is_some_and(|summary| summary.cancelled)
            || (end.summary.is_none() && end.trouble.is_none());
        let lines = lines(&end, &route);
        let more = end.summary.as_ref().map_or(0, untold);
        let later = end.later.map(|old| Job::Resume(old.into()));
        let skipped = end.summary.as_ref().map_or(0, |summary| summary.skipped);
        let ending = match (stopped, lines.is_empty(), verifies) {
            (true, ..) => Ending::Stopped,
            (_, false, _) => Ending::WithTrouble,
            _ if skipped > 0 => Ending::Skipped(skipped),
            (.., true) => Ending::Whole,
            (.., false) => Ending::Unchecked,
        };
        if stopped {
            self.offers.extend(later);
        } else if !lines.is_empty() {
            self.troubles.push(Trouble { job: later, lines, more });
        }
        self.numbers = end.last.clone();
        self.done = Some(Done { ending, route, last: end.last, verifies });
        if self.closing.is_some() {
            return vec![Effect::Exit];
        }
        self.next();
        if self.is_busy() { Vec::new() } else { vec![Effect::CallAttention] }
    }

    pub fn press(&mut self, button: Button, at: Instant) -> Vec<Effect> {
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
            (Button::ChooseFiles, _) => return vec![Effect::Choose { folder: false }],
            (Button::ChooseFolder, _) => return vec![Effect::Choose { folder: true }],
            (Button::Pause, Some(running)) => running.pause(),
            (Button::GoOn, Some(running)) => running.go_on(),
            (Button::Stop, Some(_)) => self.asking_to_stop = true,
            (Button::KeepCopying, _) => self.keep_copying(),
            (Button::StopForGood | Button::ForLater, Some(running)) => {
                let forget = button == Button::StopForGood;
                running.stop(forget);
                self.asking_to_stop = false;
                self.leave_queue(forget);
                if std::mem::take(&mut self.closing_after) {
                    self.closing = Some(at);
                }
            }
            (Button::Skip, Some(running)) => running.answer(Decision::Skip, self.same_for_all),
            (Button::Replace, Some(running)) => {
                running.answer(Decision::Replace, self.same_for_all);
            }
            (Button::KeepBoth, Some(running)) => {
                running.answer(Decision::KeepBoth, self.same_for_all);
            }
            (Button::SameForAll, _) => self.same_for_all ^= true,
            (Button::OpenFolder, _) => {
                let folder = self.done.as_ref().map(|done| done.route.folder.clone());
                return folder.map(Effect::Open).into_iter().collect();
            }
            (Button::Retry, _) => {
                let troubles = std::mem::take(&mut self.troubles);
                for job in troubles.into_iter().filter_map(|trouble| trouble.job) {
                    self.enqueue(job);
                }
            }
            (Button::CopyList, _) => return vec![Effect::CopyText(self.list())],
            // What could be tried again is offered some other day.
            (Button::Fine, _) => self.troubles.clear(),
            (Button::PickUp, _) => {
                let offer = self.offers.pop_front();
                offer.into_iter().for_each(|job| self.enqueue(job));
            }
            (Button::Forget, _) => {
                if let (Some(Job::Resume(old)), Some(store)) =
                    (self.offers.pop_front(), &self.store)
                {
                    // If it fails, it will be offered again.
                    let _ = store.forget(old.id);
                }
            }
            (_, None) => {}
        }
        // The answer has to be seen at once.
        self.sight = self.running.as_ref().map(|(_, running)| running.look());
        Vec::new()
    }

    pub fn keep_copying(&mut self) {
        self.asking_to_stop = false;
        self.closing_after = false;
    }

    /// The computer is shutting down. It says whether everything is already stopped.
    pub fn shut_down(&mut self, at: Instant) -> bool {
        if let (Some((_, running)), None) = (&self.running, self.closing) {
            running.stop(false);
            self.closing = Some(at);
            self.leave_queue(false);
        }
        !self.is_busy() || self.tick(at).contains(&Effect::Exit)
    }

    /// Those that did not begin are written down too, or forgotten.
    fn leave_queue(&mut self, forget: bool) {
        for job in self.queue.drain(..) {
            if let (false, Some(store)) = (forget, &self.store) {
                let _ = job.keep(store);
            }
        }
    }

    /// Every problem, to paste somewhere else.
    fn list(&self) -> String {
        let mut text = String::new();
        for trouble in &self.troubles {
            for (path, why) in &trouble.lines {
                text += &format!("{path}\t{why}\r\n");
            }
            if trouble.more > 0 {
                text += &format!("{}\r\n", words::and_more(trouble.more));
            }
        }
        text
    }
}

/// Done without having to copy it now.
pub fn settled(now: &Snapshot) -> u64 {
    now.confirmed_bytes + now.left_bytes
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
    (part(now.copied_bytes), part(finished))
}

fn untold(summary: &Summary) -> u64 {
    (summary.conflicts + summary.errors).saturating_sub(summary.problems.len() as u64)
}

fn lines(end: &End, route: &Route) -> Vec<(String, String)> {
    let mut lines = Vec::new();
    if let Some(summary) = &end.summary {
        if let Some((path, reason)) = &summary.rejected {
            lines.push((shown(path), words::trouble::rejection(*reason).into()));
        }
        lines.extend(
            summary
                .problems
                .iter()
                .map(|Problem { path, trouble }| (shown(path), words::trouble::why(trouble))),
        );
    }
    lines.extend(end.trouble.iter().map(|why| (route.from.clone(), why.clone())));
    lines
}

fn shown(path: &Path) -> String {
    path.display().to_string()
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
                wishes.push(Wish { source, destination, only: None, verify });
            }
        }
    }
    // Even one alone: that way it is also asked about if it already exists.
    wishes.extend(groups.into_iter().map(|(source, names)| Wish {
        source,
        destination: folder.to_owned(),
        only: Some(names),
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
            let app = App::new(Some(Self::store(&folder)), true);
            Self { folder, app }
        }

        fn store(folder: &Folder) -> Store {
            Store::at(folder.join("state"))
        }

        fn drop_on_backup(&mut self, names: &[&str]) {
            let sources = names.iter().map(|name| self.folder.join(name)).collect();
            self.app.copy(sources, &self.folder.join("backup"));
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
            assert!(scene.app.troubles.is_empty(), "{button:?}");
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
    fn leaving_it_for_later_offers_it_the_next_time() {
        let mut scene = Scene::new();
        fs::write(scene.folder.join("backup/loose.txt"), "mine").unwrap();
        // The question holds it still.
        scene.drop_on_backup(&["loose.txt", "photos"]);
        scene.drop_on_backup(&["photos/1.jpg"]);
        scene.until(is_asking);
        assert_eq!(scene.press(Button::Close), []);
        assert!(matches!(scene.app.panel(), Panel::Stop), "it does not close without asking");
        assert_eq!(scene.press(Button::KeepCopying), []);
        assert!(is_asking(&scene.app));
        scene.press(Button::Close);
        scene.press(Button::ForLater);
        let effects = scene.until(|app| !app.is_busy());
        assert_eq!(effects, [Effect::Exit]);

        scene.app = App::new(Some(Scene::store(&scene.folder)), true);
        for left in [1, 0] {
            assert!(matches!(scene.app.panel(), Panel::Offer(_)));
            scene.press(Button::PickUp);
            scene.until(|app| !app.is_busy() || is_asking(app));
            if is_asking(&scene.app) {
                scene.press(Button::Replace);
                scene.until(|app| !app.is_busy());
            }
            assert_eq!(scene.app.offers.len(), left);
        }
        assert_eq!(scene.reads("loose.txt"), "loose.txt".repeat(1000));
        assert!(scene.folder.join("backup/1.jpg").exists());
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
            Job::New(jobs.pop().unwrap()).keep(&store).unwrap();
        };
        save(!verify);
        scene.app = App::new(Some(store.clone()), !verify);
        assert!(matches!(scene.app.panel(), Panel::Offer(_)));
        // The same copy was requested again while the offer was on screen.
        save(verify);
        scene.press(Button::PickUp);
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
        assert!(matches!(scene.app.panel(), Panel::Troubles) && scene.app.can_retry());
        let [Effect::CopyText(list)] = &scene.press(Button::CopyList)[..] else { panic!() };
        assert!(list.contains("1.jpg\t"), "{list}");
        drop(busy);
        scene.press(Button::Retry);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::Whole);
        assert!(scene.app.troubles.is_empty());
    }

    #[test]
    fn copying_something_onto_itself_is_explained() {
        let mut scene = Scene::new();
        let sources = vec![scene.folder.join("loose.txt")];
        let folder = scene.folder.path().to_owned();
        scene.app.copy(sources, &folder);
        scene.until(|app| !app.is_busy());
        assert_ended(&scene.app, Ending::WithTrouble);
        assert!(!scene.app.can_retry());
        assert_eq!(scene.press(Button::Fine), []);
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
