//! Disks that fail in one place and work in the rest, and disks that go silent.
#![cfg(windows)]

use fiu_core::checkpoint::{Checkpoint, Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{
    Progress, Request, Side, Summary, TEMPORARY_PREFIX, Trouble, Verify, copy, is_damaged,
    is_silent,
};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_lab::failing::{FailingDisk, Fault, timed};
use fiu_lab::folder::{Folder, sample};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::{fs, thread};

const FILES: u8 = 6;
/// The one that cannot be read.
const BAD: u8 = 2;
/// Where, inside that file.
const PLACE: usize = 983_040;
const SECTORS: usize = 4096;

struct Scene {
    disk: FailingDisk,
    from: PathBuf,
    /// In a disk that works.
    folder: Folder,
    contents: Vec<Vec<u8>>,
}

impl Scene {
    fn new(file_system: &str, size: usize) -> Self {
        let disk = FailingDisk::create(file_system, 200).unwrap();
        let sample = sample(size);
        let contents: Vec<Vec<u8>> =
            (0..FILES).map(|n| sample.iter().map(|byte| byte ^ (n * 17)).collect()).collect();
        let from = disk.root().join("from");
        fs::create_dir(&from).unwrap();
        for (n, content) in contents.iter().enumerate() {
            fs::write(from.join(format!("{n}.bin")), content).unwrap();
        }
        disk.forget_what_was_read().unwrap();
        Self { disk, from, folder: Folder::new(), contents }
    }

    fn fail(&self, fault: Fault) {
        let place = PLACE.min(self.contents[0].len() / 2 / SECTORS * SECTORS);
        let bad = &self.contents[usize::from(BAD)][place..place + SECTORS];
        assert_eq!(self.disk.fail_at(bad, fault), SECTORS);
    }

    fn to(&self) -> PathBuf {
        self.folder.join("to")
    }

    /// Everything arrived except the bad one, and nothing else is there.
    fn assert_the_rest_arrived(&self) {
        for (n, content) in self.contents.iter().enumerate() {
            let there = self.to().join(format!("{n}.bin"));
            if n == usize::from(BAD) {
                assert!(!there.exists());
            } else {
                assert!(fs::read(there).unwrap() == *content, "{n} is not the same");
            }
        }
        assert_eq!(temporaries(&self.to()), 0);
    }
}

fn temporaries(folder: &Path) -> usize {
    let names = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name());
    names.filter(|name| name.to_string_lossy().starts_with(TEMPORARY_PREFIX)).count()
}

fn run(from: &Path, to: &Path, verify: Verify, control: &Control) -> Summary {
    let progress = Progress::default();
    copy(&Request { verify, ..Request::new(from, to, control, &progress) })
}

/// The only problem is the bad file, for that reason.
fn assert_only_the_bad_one(summary: &Summary, is_expected: fn(&io::Error) -> bool) {
    assert_eq!((summary.errors, summary.conflicts), (1, 0), "{:?}", summary.problems);
    let problem = &summary.problems[0];
    assert!(problem.path.ends_with(format!("from/{BAD}.bin")), "{problem:?}");
    let Trouble::Failed { error, .. } = &problem.trouble else { panic!("{problem:?}") };
    assert!(is_expected(error), "{error:?}");
    assert!(summary.worth_retrying && !summary.is_halfway());
}

fn a_damaged_sector(file_system: &str, size: usize) {
    for verify in [Verify::Blake3, Verify::None] {
        let scene = Scene::new(file_system, size);
        scene.fail(Fault::Unreadable(Duration::from_millis(100)));
        let (summary, took) = timed(|| run(&scene.from, &scene.to(), verify, &Control::new()));
        println!("{file_system}, {size} bytes, {verify:?}: {took:?}, {} hits", scene.disk.hits());
        assert_eq!(summary.published, u64::from(FILES) - 1);
        assert_only_the_bad_one(&summary, is_damaged);
        scene.assert_the_rest_arrived();
    }
}

#[test]
#[ignore = "needs administrator permission"]
fn a_damaged_sector_costs_only_its_file_on_ntfs() {
    a_damaged_sector("NTFS", 3_000_000);
}

#[test]
#[ignore = "needs administrator permission"]
fn a_damaged_sector_costs_only_its_file_on_exfat() {
    a_damaged_sector("exFAT", 3_000_000);
}

#[test]
#[ignore = "needs administrator permission"]
fn a_damaged_sector_costs_only_its_file_if_it_is_small() {
    a_damaged_sector("NTFS", 300_000);
}

#[test]
#[ignore = "needs administrator permission"]
fn a_damaged_sector_costs_only_its_file_if_it_is_big() {
    a_damaged_sector("exFAT", 20_000_000);
}

/// The disk insists for a while, and nothing else is answered in the meantime.
fn an_insistent_disk(file_system: &str, size: usize) {
    let scene = Scene::new(file_system, size);
    scene.fail(Fault::Silent);
    let control = Control::with_patience(Duration::from_secs(2));
    let (summary, took) = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_secs(12));
            scene.disk.heal();
        });
        timed(|| run(&scene.from, &scene.to(), Verify::Blake3, &control))
    });
    println!("{file_system}, {size} bytes: {took:?}");
    assert_eq!(summary.published, u64::from(FILES) - 1);
    assert_only_the_bad_one(&summary, is_silent);
    // Windows lets go of what was left behind.
    thread::sleep(Duration::from_secs(1));
    scene.assert_the_rest_arrived();
}

#[test]
#[ignore = "needs administrator permission"]
fn a_disk_that_insists_costs_only_that_file() {
    an_insistent_disk("NTFS", 3_000_000);
}

#[test]
#[ignore = "needs administrator permission"]
fn a_disk_that_insists_costs_only_that_file_if_it_is_small() {
    an_insistent_disk("exFAT", 300_000);
}

#[test]
#[ignore = "needs administrator permission"]
fn a_disk_that_never_comes_back_stops_the_copy() {
    let scene = Scene::new("NTFS", 3_000_000);
    scene.fail(Fault::Silent);
    let control = Control::with_patience(Duration::from_millis(500));
    let (summary, took) = timed(|| run(&scene.from, &scene.to(), Verify::Blake3, &control));
    println!("{took:?}: {:?}", summary.problems);
    assert_eq!(summary.silent, Some(Side::Source));
    assert!(summary.is_halfway() && summary.published >= u64::from(BAD));
    // The one that was in the way is told about, and nobody blames the rest.
    assert_eq!(summary.errors, 1);
    assert!(took < Duration::from_secs(25));
}

#[test]
#[ignore = "needs administrator permission"]
fn stopping_does_not_wait_for_a_silent_disk() {
    for postpone in [false, true] {
        let scene = Scene::new("NTFS", 3_000_000);
        scene.fail(Fault::Silent);
        let control = Control::new();
        let (summary, took) = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_secs(2));
                if postpone { control.postpone() } else { control.cancel() }
            });
            timed(|| run(&scene.from, &scene.to(), Verify::Blake3, &control))
        });
        println!("{took:?}");
        assert!(summary.cancelled);
        assert_eq!(summary.errors, 0, "{:?}", summary.problems);
        assert!(took < Duration::from_secs(7), "{took:?}");
    }
}

/// Without the destination there is nothing to go on with.
#[test]
#[ignore = "needs administrator permission"]
fn a_silent_destination_stops_the_copy() {
    struct Silence<'a>(&'a FailingDisk);

    impl Checkpoint for Silence<'_> {
        fn reached(&self, step: Step, _: &Path) -> io::Result<()> {
            if step == Step::Published {
                self.0.fail_everywhere(Fault::Silent);
            }
            Ok(())
        }
    }

    for size in [300_000, 3_000_000, 20_000_000] {
        let scene = Scene::new("exFAT", size);
        let (good, to) = (scene.folder.join("good"), scene.disk.root().join("to"));
        fs::create_dir(&good).unwrap();
        for (n, content) in scene.contents.iter().enumerate() {
            fs::write(good.join(format!("{n}.bin")), content).unwrap();
        }
        let control = Control::with_patience(Duration::from_secs(1));
        let progress = Progress::default();
        let checkpoint = &Silence(&scene.disk);
        let (summary, took) = timed(|| {
            copy(&Request { checkpoint, ..Request::new(&good, &to, &control, &progress) })
        });
        println!("{size} bytes: {took:?}");
        assert_eq!(summary.silent, Some(Side::Destination), "{summary:?}");
        assert_eq!((summary.published, summary.errors), (1, 0), "{:?}", summary.problems);
        assert!(took < Duration::from_secs(20));
    }
}

fn wanted<'a>(scene: &'a Scene, to: &'a Path, moves: bool) -> Wanted<'a> {
    Wanted {
        source: &scene.from,
        destination: to,
        only: None,
        moves,
        verify: Verify::Blake3,
        jobs: 1,
    }
}

/// What was in the way the first time is left for the end.
#[test]
#[ignore = "needs administrator permission"]
fn the_second_time_it_begins_with_the_healthy_ones() {
    /// Stops after so many files.
    struct Watch<'a>(&'a Progress, &'a Control, AtomicU64);

    impl Checkpoint for Watch<'_> {
        fn reached(&self, step: Step, _: &Path) -> io::Result<()> {
            if step == Step::Published {
                assert!(self.2.load(Ordering::SeqCst) > 0 || self.0.look().errors == 0);
                if self.0.look().errors > 0 {
                    self.1.postpone();
                }
            }
            Ok(())
        }
    }

    let scene = Scene::new("NTFS", 3_000_000);
    scene.fail(Fault::Unreadable(Duration::from_millis(50)));
    let (store, to) = (Store::at(scene.folder.join("unfinished")), scene.to());
    for turn in 0..2 {
        let (control, progress) = (Control::new(), Progress::default());
        let watch = Watch(&progress, &control, AtomicU64::new(1 - turn));
        let operation = store.begin(&wanted(&scene, &to, false)).unwrap();
        let ran = operation.run(&control, &progress, None, &watch);
        let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
        println!("{} published, {} there", summary.published, summary.confirmed);
        if turn == 0 {
            assert!(summary.cancelled && summary.published == u64::from(BAD) + 1);
        } else {
            assert_only_the_bad_one(&summary, is_damaged);
        }
    }
    scene.assert_the_rest_arrived();
}

#[test]
#[ignore = "needs administrator permission"]
fn a_move_from_a_damaged_disk_deletes_nothing() {
    let scene = Scene::new("NTFS", 3_000_000);
    scene.fail(Fault::Unreadable(Duration::from_millis(50)));
    let (store, to) = (Store::at(scene.folder.join("unfinished")), scene.to());
    let (control, progress) = (Control::new(), Progress::default());
    let operation = store.begin(&wanted(&scene, &to, true)).unwrap();
    let ran = operation.run(&control, &progress, None, &Unattended);
    let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
    assert_only_the_bad_one(&summary, is_damaged);
    assert_eq!(summary.removed, 0);
    assert_eq!(fs::read_dir(&scene.from).unwrap().count(), usize::from(FILES));
    scene.assert_the_rest_arrived();
}
