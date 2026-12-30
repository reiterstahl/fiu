//! What happens when the name is taken and somebody decides, and other things people do from a
//! window: choosing some files, and pausing.
#![cfg(windows)]

use fiu_core::checkpoint::{Checkpoint, Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{
    Clash, Decision, Judge, Naming, Progress, Rejection, Request, Summary, Trouble, copy,
};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_lab::faults::{DoAt, FailAt};
use fiu_lab::folder::{Folder, contents, sample, temporaries};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

/// Always says the same, and writes down what it was asked about.
struct Always(Option<Decision>, Mutex<Vec<String>>);

impl Always {
    fn new(decision: Decision) -> Self {
        Self(Some(decision), Mutex::default())
    }

    fn asked(&self) -> Vec<String> {
        let mut names = self.1.lock().unwrap().clone();
        names.sort();
        names
    }
}

impl Judge for Always {
    fn decide(&self, clash: &Clash) -> Option<Decision> {
        let name = clash.path.file_name().unwrap().to_str().unwrap();
        self.1.lock().unwrap().push(name.to_owned());
        self.0
    }
}

/// Five files arrive, and two of the names are taken.
fn scene() -> Folder {
    let folder = Folder::new();
    for name in ["from/inner", "to/inner"] {
        fs::create_dir_all(folder.join(name)).unwrap();
    }
    for name in ["a.jpg", "b", "inner/c.tar.gz", "inner/d", "e"] {
        fs::write(folder.join("from").join(name), format!("new {name}")).unwrap();
    }
    fs::write(folder.join("to/a.jpg"), "old a").unwrap();
    fs::write(folder.join("to/inner/c.tar.gz"), "old c").unwrap();
    folder
}

fn run(folder: &Folder, judge: &dyn Judge, checkpoint: &dyn Checkpoint) -> Summary {
    let (from, to) = (folder.join("from"), folder.join("to"));
    let (control, progress) = (Control::new(), Progress::default());
    let base = Request::new(&from, &to, &control, &progress);
    let summary = copy(&Request { judge: Some(judge), checkpoint, jobs: 2, ..base });
    let now = progress.look();
    // Nothing is left out of the accounts, or a bar would never get to the end.
    assert_eq!(now.published_bytes + now.confirmed_bytes + now.left_bytes, now.found_bytes);
    summary
}

fn text(folder: &Folder, name: &str) -> String {
    fs::read_to_string(folder.join(name)).unwrap()
}

#[test]
fn replacing_only_touches_what_was_asked() {
    let folder = scene();
    let judge = Always::new(Decision::Replace);
    let summary = run(&folder, &judge, &Unattended);
    assert!(summary.is_complete(), "{summary:?}");
    assert_eq!(summary.published, 5);
    assert_eq!(judge.asked(), ["a.jpg", "c.tar.gz"]);
    assert!(contents(&folder.join("from")) == contents(&folder.join("to")));
}

/// Keeps both, and writes down where each one comes from and the name that it was promised.
struct Promised(Naming, Mutex<Vec<(PathBuf, OsString)>>);

impl Judge for Promised {
    fn decide(&self, clash: &Clash) -> Option<Decision> {
        let name = (clash.free_name)(self.0).unwrap();
        self.1.lock().unwrap().push((clash.source.to_owned(), name));
        Some(Decision::KeepBoth(self.0))
    }
}

#[test]
fn keeping_both_finds_a_free_name_and_says_it_before() {
    let ways = [
        (Naming::Parentheses, "a (2).jpg", "a (3).jpg", "c.tar (2).gz"),
        (Naming::Hyphen, "a-001.jpg", "a-002.jpg", "c.tar-001.gz"),
        (Naming::Underscore, "a_001.jpg", "a_002.jpg", "c.tar_001.gz"),
    ];
    for (naming, taken, free, inner) in ways {
        let folder = scene();
        fs::write(folder.join("to").join(taken), "older a").unwrap();
        let judge = Promised(naming, Mutex::default());
        let summary = run(&folder, &judge, &Unattended);
        assert!(summary.is_complete(), "{summary:?}");
        assert_eq!(text(&folder, "to/a.jpg"), "old a");
        assert_eq!(text(&folder, &format!("to/{taken}")), "older a");
        assert_eq!(text(&folder, &format!("to/{free}")), "new a.jpg");
        assert_eq!(text(&folder, "to/inner/c.tar.gz"), "old c");
        assert_eq!(text(&folder, &format!("to/inner/{inner}")), "new inner/c.tar.gz");
        let mut promised = judge.1.into_inner().unwrap();
        promised.sort();
        assert_eq!(promised.iter().map(|it| &it.1).collect::<Vec<_>>(), [free, inner]);
        assert!(promised[0].0.ends_with(r"from\a.jpg"), "{promised:?}");
        assert!(promised.iter().all(|(source, _)| source.is_file()), "{promised:?}");
    }
}

/// With a number it does not fit. It is a failure, and not a reason to look for names forever.
#[test]
fn a_name_without_room_for_a_number_is_a_failure() {
    let folder = scene();
    let name = "x".repeat(254);
    for side in ["from", "to"] {
        fs::write(folder.join(side).join(&name), side).unwrap();
    }
    let judge = Always::new(Decision::KeepBoth(Naming::Hyphen));
    let summary = run(&folder, &judge, &Unattended);
    assert_eq!((summary.published, summary.errors), (5, 1), "{summary:?}");
    assert_eq!(text(&folder, &format!("to/{name}")), "to");
}

#[test]
fn skipping_leaves_it_and_is_not_an_error() {
    let folder = scene();
    let summary = run(&folder, &Always::new(Decision::Skip), &Unattended);
    assert!(summary.is_complete(), "{summary:?}");
    assert_eq!((summary.published, summary.skipped), (3, 2));
    assert_eq!(text(&folder, "to/a.jpg"), "old a");
}

/// The old one only goes away when the new one is checked and ready.
#[test]
fn a_failure_while_replacing_keeps_the_old_one() {
    for step in [Step::TemporaryCreated, Step::Copied, Step::Verified] {
        let folder = scene();
        let fail = FailAt { step, os_error: 1117 };
        let summary = run(&folder, &Always::new(Decision::Replace), &fail);
        assert_eq!((summary.published, summary.errors), (0, 5), "{summary:?}");
        assert_eq!(text(&folder, "to/a.jpg"), "old a");
        assert_eq!(text(&folder, "to/inner/c.tar.gz"), "old c");
        assert!(temporaries(&folder.join("to")).is_empty());
    }
}

/// Agreeing to replace one file is not agreeing to replace whatever comes later.
#[test]
fn if_it_changes_after_deciding_it_asks_again() {
    let folder = scene();
    let changed = Mutex::new(false);
    let edit = DoAt(Step::Verified, |to: &Path| {
        if to.ends_with("a.jpg") && !std::mem::replace(&mut *changed.lock().unwrap(), true) {
            fs::write(to, "edited just now").unwrap();
        }
    });
    let judge = Always::new(Decision::Replace);
    let summary = run(&folder, &judge, &edit);
    assert!(summary.is_complete(), "{summary:?}");
    assert_eq!(judge.asked(), ["a.jpg", "a.jpg", "c.tar.gz"]);
}

/// Two names for one file: replacing it with itself would lose it.
#[test]
fn a_file_is_never_replaced_with_itself() {
    let folder = Folder::new();
    fs::create_dir_all(folder.join("from")).unwrap();
    fs::create_dir_all(folder.join("to")).unwrap();
    fs::write(folder.join("from/a"), "content").unwrap();
    fs::hard_link(folder.join("from/a"), folder.join("to/a")).unwrap();
    let judge = Always::new(Decision::Replace);
    let summary = run(&folder, &judge, &Unattended);
    assert!(judge.asked().is_empty());
    let trouble = &summary.problems[0].trouble;
    assert!(matches!(trouble, Trouble::Unsuitable(Rejection::SameFile)), "{summary:?}");
    assert_eq!(text(&folder, "from/a"), "content");
}

struct Waits(Mutex<Receiver<Decision>>);

impl Judge for Waits {
    fn decide(&self, _: &Clash) -> Option<Decision> {
        self.0.lock().unwrap().recv().ok()
    }
}

#[test]
fn everything_else_goes_on_while_somebody_thinks() {
    let folder = scene();
    let (answer, answers) = channel();
    let judge = Waits(Mutex::new(answers));
    let (from, to) = (folder.join("from"), folder.join("to"));
    let (control, progress) = (Control::new(), Progress::default());
    thread::scope(|scope| {
        let engine = scope.spawn(|| {
            copy(&Request { judge: Some(&judge), ..Request::new(&from, &to, &control, &progress) })
        });
        for _ in 0..1000 {
            if progress.look().published_files == 3 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(progress.look().published_files, 3);
        assert!(!engine.is_finished());
        answer.send(Decision::Replace).unwrap();
        // Without an answer for the second one, it stays for later.
        drop(answer);
        let summary = engine.join().unwrap();
        assert!(summary.cancelled);
        assert_eq!((summary.published, summary.errors), (4, 0));
    });
}

/// Cut right after publishing the one that arrives with another name.
#[test]
fn decisions_are_remembered_and_nothing_arrives_twice() {
    let folder = scene();
    let (from, to) = (folder.join("from"), folder.join("to"));
    let store = Store::at(folder.join("state"));
    let begin = || {
        let wanted = Wanted {
            source: &from,
            destination: &to,
            only: None,
            moves: false,
            verify: fiu_core::copy::Verify::Blake3,
            jobs: 1,
        };
        store.begin(&wanted).unwrap()
    };
    let control = Control::new();
    let cut = DoAt(Step::Published, |path: &Path| {
        if path.to_str().unwrap().contains("(2)") {
            control.cancel();
        }
    });
    let both = Always::new(Decision::KeepBoth(Naming::default()));
    let ran = begin().run(&control, &Progress::default(), Some(&both), &cut);
    assert!(matches!(ran, Ran::Halfway(..)), "{ran:?}");
    let first = both.asked();
    assert_eq!(first.len(), 1);

    let skip = Always::new(Decision::Skip);
    let ran = begin().run(&Control::new(), &Progress::default(), Some(&skip), &Unattended);
    let Ran::Finished(summary) = ran else { panic!("{ran:?}") };
    assert!(summary.is_complete(), "{summary:?}");
    let second = skip.asked();
    assert_eq!(second.len(), 1);
    assert_ne!(first, second, "it asked twice about the same file");
    // The five from before counting the two old ones, plus the one with another name.
    let files = contents(&to).into_values().flatten().count();
    assert_eq!(files, 6, "{:?}", contents(&to).keys());
}

#[test]
fn a_selection_brings_only_what_was_chosen() {
    let folder = scene();
    let (from, to) = (folder.join("from"), folder.join("new"));
    fs::create_dir(&to).unwrap();
    let written = fs::metadata(&from).unwrap().modified().unwrap();
    let (control, progress) = (Control::new(), Progress::default());
    let only: Vec<OsString> = ["b", "inner", "missing"].map(OsString::from).into();
    let base = Request::new(&from, &to, &control, &progress);
    let summary = copy(&Request { only: Some(&only), ..base });
    assert_eq!((summary.published, summary.errors), (3, 1), "{summary:?}");
    assert!(summary.problems[0].path.ends_with("missing"));
    let names: Vec<_> = contents(&to).into_keys().collect();
    assert_eq!(names, ["b", "inner", r"inner\c.tar.gz", r"inner\d"].map(Path::new));
    assert_ne!(fs::metadata(&to).unwrap().modified().unwrap(), written, "it is not a copy of it");
}

#[test]
fn a_selection_can_go_next_to_the_original_but_not_inside_itself() {
    let folder = scene();
    let from = folder.join("from");
    let (control, progress) = (Control::new(), Progress::default());
    let bring = |to: &Path| {
        let only = [OsString::from("inner"), OsString::from("b")];
        copy(&Request { only: Some(&only), ..Request::new(&from, to, &control, &progress) })
    };
    let summary = bring(&from.join("backup"));
    assert!(summary.is_complete(), "{summary:?}");
    assert_eq!(text(&folder, "from/backup/inner/d"), "new inner/d");
    let before = contents(&from);
    for to in [from.clone(), from.join("inner"), from.join("inner/deeper")] {
        let summary = bring(&to);
        assert!(matches!(summary.rejected, Some((_, Rejection::Overlap))), "{to:?}: {summary:?}");
    }
    assert!(contents(&from) == before);
}

#[test]
fn a_pause_stops_everything_and_then_it_goes_on() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    fs::create_dir(&from).unwrap();
    for number in 0..200 {
        fs::write(from.join(number.to_string()), sample(20_000)).unwrap();
    }
    fs::write(from.join("big"), sample(12 << 20)).unwrap();
    let (control, progress) = (Control::new(), Progress::default());
    let was_pressed = AtomicBool::new(false);
    let press = DoAt(Step::Published, |_: &Path| {
        // Among four, nobody may get to see an exact number.
        if progress.look().published_files >= 20 && !was_pressed.swap(true, Ordering::SeqCst) {
            control.pause();
        }
    });
    let summary = thread::scope(|scope| {
        let engine = scope.spawn(|| {
            let base = Request::new(&from, &to, &control, &progress);
            copy(&Request { jobs: 4, checkpoint: &press, ..base })
        });
        while !control.is_paused() {
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(Duration::from_millis(300));
        let before = progress.look();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(progress.look(), before, "something went on during the pause");
        assert!(before.published_files < 100);
        control.go_on();
        engine.join().unwrap()
    });
    assert!(summary.is_complete(), "{summary:?}");
    assert!(contents(&from) == contents(&to));
}
