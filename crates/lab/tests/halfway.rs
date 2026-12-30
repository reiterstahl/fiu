//! Big files that stop in the middle, and go on from there another day.
#![cfg(windows)]

use fiu_core::checkpoint::{Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{Clash, Decision, Judge, Progress, Side, Snapshot, Summary, Verify};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::faults::DoAt;
use fiu_lab::folder::{Folder, contents, sample, temporaries};
use std::fs::{self, File, FileTimes};
use std::io::{Seek, SeekFrom, Write};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use std::{env, thread};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};

const MEGA: u64 = 1 << 20;
const SIZE: u64 = 60 * MEGA + 1234;

struct Scene {
    folder: Folder,
    from: PathBuf,
    to: PathBuf,
    verify: Verify,
}

impl Scene {
    /// A big file inside a folder, next to a small one.
    fn new() -> Self {
        let folder = Folder::new();
        let (from, to) = (folder.join("from"), folder.join("to"));
        let scene = Self { folder, from, to, verify: Verify::Blake3 };
        scene.plant();
        scene
    }

    fn plant(&self) {
        fs::create_dir_all(self.from.join("inner")).unwrap();
        fs::write(self.big(), sample(SIZE as usize)).unwrap();
        fs::write(self.from.join("small"), "content").unwrap();
    }

    fn big(&self) -> PathBuf {
        self.from.join("inner/big.iso")
    }

    fn inner(&self) -> PathBuf {
        self.to.join("inner")
    }

    fn store(&self) -> Store {
        Store::at(self.folder.join("state"))
    }

    fn run_with(&self, control: &Control, judge: Option<&dyn Judge>) -> (Ran, Snapshot) {
        let progress = Progress::default();
        let wanted = Wanted {
            source: &self.from,
            destination: &self.to,
            only: None,
            moves: false,
            verify: self.verify,
            jobs: 2,
        };
        let ran = self.store().begin(&wanted).unwrap().run(control, &progress, judge, &Unattended);
        (ran, progress.look())
    }

    /// Stops as soon as the big file gets to that point.
    fn stopped_at(&self, bytes: u64, stop: impl Fn(&Control) + Sync) -> (Summary, Snapshot) {
        let (control, progress) = (Control::new(), Progress::default());
        let wanted = Wanted {
            source: &self.from,
            destination: &self.to,
            only: None,
            moves: false,
            verify: self.verify,
            jobs: 2,
        };
        let operation = self.store().begin(&wanted).unwrap();
        let has_ended = AtomicBool::new(false);
        let ran = thread::scope(|scope| {
            scope.spawn(|| {
                be_quick();
                while !progress.look().active.iter().any(|file| file.copied >= bytes) {
                    if has_ended.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::yield_now();
                }
                stop(&control);
            });
            let ran = operation.run(&control, &progress, None, &Unattended);
            has_ended.store(true, Ordering::Relaxed);
            ran
        });
        let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
        (summary, progress.look())
    }

    fn postponed_at(&self, bytes: u64) -> Snapshot {
        let (summary, now) = self.stopped_at(bytes, Control::postpone);
        assert!(summary.cancelled && summary.problems.is_empty(), "{summary:?}");
        assert_eq!(now.halfway.len(), 1, "{now:?}");
        assert!(now.active.is_empty());
        assert_eq!(temporaries(&self.inner()).len(), 1);
        now
    }

    /// Gets to the end, and everything has to be there.
    #[track_caller]
    fn finish(&self) -> Snapshot {
        let (ran, now) = self.run_with(&Control::new(), None);
        let Ran::Finished(summary) = ran else { panic!("{ran:?}") };
        assert!(summary.is_complete(), "{summary:?}");
        self.assert_all_there();
        now
    }

    #[track_caller]
    fn assert_all_there(&self) {
        assert!(contents(&self.from) == contents(&self.to));
        assert!(self.store().unfinished().unwrap().is_empty());
        for name in ["inner", "inner/big.iso"] {
            let [before, after] =
                [&self.from, &self.to].map(|side| fs::metadata(side.join(name)).unwrap());
            assert_eq!(before.last_write_time(), after.last_write_time(), "{name}");
            assert_eq!(before.creation_time(), after.creation_time(), "{name}");
            assert_eq!(before.file_attributes(), after.file_attributes(), "{name}");
        }
    }
}

/// Whoever stops a copy in the middle has to see it go by, however busy the computer is.
fn be_quick() {
    // SAFETY: it only changes the thread that calls it.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

#[test]
fn those_waiting_for_their_turn_do_not_begin() {
    let scene = Scene::new();
    for number in 0..5 {
        fs::copy(scene.big(), scene.from.join(format!("inner/other {number}"))).unwrap();
    }
    let (summary, now) = scene.stopped_at(5 * MEGA, Control::postpone);
    assert!(summary.cancelled && summary.problems.is_empty(), "{summary:?}");
    let left = temporaries(&scene.inner());
    assert_eq!(left.len(), now.halfway.len(), "{left:?}");
    assert!(left.len() <= 2, "{left:?}");
    scene.finish();
}

/// It must not say that something is there because it was there once.
#[test]
fn how_far_it_got_does_not_count_what_somebody_deleted() {
    let scene = Scene::new();
    let done = || scene.store().unfinished().unwrap()[0].reached.unwrap();
    fs::write(scene.from.join("held"), "held").unwrap();
    let held = File::options().read(true).share_mode(0).open(scene.from.join("held")).unwrap();
    let run = || assert!(matches!(scene.run_with(&Control::new(), None).0, Ran::Halfway(..)));
    run();
    assert_eq!((done().done, done().files), (SIZE + 7, 2));
    run();
    assert_eq!((done().done, done().files), (SIZE + 7, 2));
    fs::remove_dir_all(&scene.to).unwrap();
    let now = scene.stopped_at(MEGA, Control::postpone).1;
    // It may have stopped without having looked at the small one yet.
    assert!(done().done <= now.safe_bytes() + 7, "{:?} {now:?}", done());
    assert!(done().files <= now.published_files + 1, "{:?} {now:?}", done());
    drop(held);
    scene.finish();
}

#[test]
fn it_goes_on_from_the_middle_of_a_file() {
    for verify in [Verify::Blake3, Verify::None] {
        let scene = Scene { verify, ..Scene::new() };
        let stream = PathBuf::from(format!("{}:Zone.Identifier", scene.big().display()));
        fs::write(&stream, "[ZoneTransfer]").unwrap();
        let old = SystemTime::now() - Duration::from_secs(400 * 24 * 3600);
        let file = File::options().write(true).open(scene.big()).unwrap();
        file.set_times(FileTimes::new().set_modified(old).set_created(old)).unwrap();
        let mut permissions = file.metadata().unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(scene.big(), permissions).unwrap();
        drop(file);

        let before = scene.postponed_at(30 * MEGA);
        let unfinished = scene.store().unfinished().unwrap();
        let reached = unfinished[0].reached.unwrap();
        assert_eq!((reached.done, reached.total), (before.safe_bytes(), SIZE + 7));
        assert!(reached.done >= 30 * MEGA);

        let now = scene.finish();
        println!("{verify:?}: it kept {} MiB", now.kept_bytes / MEGA);
        assert!(now.kept_bytes >= 28 * MEGA, "it only kept {}", now.kept_bytes);
        assert_eq!(now.kept_bytes + now.copied_bytes + now.confirmed_bytes, SIZE + 7);
        let there = format!("{}:Zone.Identifier", scene.inner().join("big.iso").display());
        assert_eq!(fs::read_to_string(there).unwrap(), "[ZoneTransfer]");
        for side in [&scene.from, &scene.to] {
            Command::new("attrib").arg("-r").arg(side.join("inner/big.iso")).status().unwrap();
        }
    }
}

#[test]
fn a_file_on_its_own_goes_on_too() {
    let folder = Folder::new();
    let (from, to) = (folder.join("big.iso"), folder.join("copy.iso"));
    fs::write(&from, sample(SIZE as usize)).unwrap();
    let store = Store::at(folder.join("state"));
    let wanted = Wanted {
        source: &from,
        destination: &to,
        only: None,
        moves: false,
        verify: Verify::Blake3,
        jobs: 1,
    };
    let (control, progress) = (Control::new(), Progress::default());
    let operation = store.begin(&wanted).unwrap();
    let stop = DoAt(Step::Copied, |_: &Path| control.postpone());
    let ran = operation.run(&control, &progress, None, &stop);
    assert!(matches!(ran, Ran::Halfway(..)), "{ran:?}");
    assert!(!to.exists());
    let progress = Progress::default();
    let ran = store.begin(&wanted).unwrap().run(&Control::new(), &progress, None, &Unattended);
    assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
    let now = progress.look();
    assert_eq!((now.kept_bytes, now.copied_bytes), (SIZE, 0), "it was all there");
    assert!(fs::read(&from).unwrap() == fs::read(&to).unwrap());
    assert!(temporaries(folder.path()).is_empty());
}

#[test]
fn it_can_stop_many_times() {
    let scene = Scene::new();
    for stop in 1..6 {
        let now = scene.postponed_at(stop * 10 * MEGA);
        assert!(now.halfway[0].copied >= stop * 10 * MEGA);
    }
    assert!(scene.finish().kept_bytes >= 48 * MEGA);
}

#[test]
fn garbage_with_the_same_number_in_another_folder_is_deleted() {
    let scene = Scene::new();
    scene.postponed_at(8 * MEGA);
    // Only the numbers of the big ones are written down, so an abrupt end can leave this.
    let kept = temporaries(&scene.inner()).remove(0);
    fs::write(scene.to.join(kept.file_name().unwrap()), "garbage").unwrap();
    let now = scene.finish();
    assert!(now.kept_bytes >= 8 * MEGA, "the good one was still of use: {now:?}");
    for folder in [&scene.to, &scene.inner()] {
        assert!(temporaries(folder).is_empty());
    }
}

/// The one that was stopped for good is gone, but its number is still written down. If another file
/// got that name, the big one would take it for its own.
#[test]
fn what_is_gone_leaves_its_name_to_nobody() {
    let scene = Scene::new();
    // On its own, so that it is the first one in both runs.
    fs::remove_file(scene.from.join("small")).unwrap();
    scene.stopped_at(30 * MEGA, Control::cancel);
    assert!(temporaries(&scene.inner()).is_empty());
    // The first ones hold their names, and the rest give them time before the big one.
    for number in 10..50 {
        fs::write(scene.from.join(format!("inner/a{number}")), "content").unwrap();
    }

    let is_big_there = || scene.inner().join("big.iso").exists();
    let was_free = AtomicBool::new(true);
    let hold = DoAt(Step::TemporaryCreated, |file: &Path| {
        if ["a10", "a11", "a12"].iter().any(|name| file.ends_with(name)) {
            let begun = Instant::now();
            while !is_big_there() && begun.elapsed() < Duration::from_secs(20) {
                thread::sleep(Duration::from_millis(5));
            }
            if !is_big_there() {
                was_free.store(false, Ordering::Relaxed);
            }
        }
    });
    let wanted = Wanted {
        source: &scene.from,
        destination: &scene.to,
        only: None,
        moves: false,
        verify: scene.verify,
        jobs: 4,
    };
    let operation = scene.store().begin(&wanted).unwrap();
    let ran = operation.run(&Control::new(), &Progress::default(), None, &hold);
    assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
    assert!(was_free.load(Ordering::Relaxed), "the big one was waiting for the other");
    scene.assert_all_there();
}

fn change(path: &Path, place: u64, bytes: &[u8]) {
    let mut file = File::options().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(place)).unwrap();
    file.write_all(bytes).unwrap();
}

/// A power cut can leave anything there.
#[test]
fn what_is_damaged_is_written_again() {
    for (what, expected) in [("a byte", 5), ("the end", 7), ("everything", 0)] {
        let scene = Scene::new();
        scene.postponed_at(30 * MEGA);
        let temporary = &temporaries(&scene.inner())[0];
        match what {
            "a byte" => {
                let byte = fs::read(temporary).unwrap()[5 * MEGA as usize + 77];
                change(temporary, 5 * MEGA + 77, &[byte ^ 1]);
            }
            "the end" => {
                let file = File::options().write(true).open(temporary).unwrap();
                file.set_len(7 * MEGA + 99).unwrap();
            }
            _ => fs::remove_file(temporary).unwrap(),
        }
        assert_eq!(scene.finish().kept_bytes / MEGA, expected, "{what}");
    }
}

#[test]
fn if_the_original_changed_the_copy_is_of_the_new_one() {
    for size in [SIZE - 25 * MEGA, SIZE, SIZE + 3 * MEGA] {
        let scene = Scene::new();
        scene.postponed_at(40 * MEGA);
        let big = scene.big();
        change(&big, 12 * MEGA, b"something else");
        File::options().write(true).open(&big).unwrap().set_len(size).unwrap();
        assert_eq!(scene.finish().kept_bytes / MEGA, 12, "{size}");
    }
}

#[test]
fn stopping_for_good_or_forgetting_leaves_nothing_halfway() {
    let scene = Scene::new();
    let (first, _) = scene.stopped_at(30 * MEGA, Control::cancel);
    assert!(temporaries(&scene.inner()).is_empty());
    let second = scene.postponed_at(30 * MEGA);
    let id = scene.store().unfinished().unwrap()[0].id;
    scene.store().forget(id).unwrap();
    assert!(temporaries(&scene.inner()).is_empty());
    assert!(scene.store().unfinished().unwrap().is_empty());
    // On a slow drive the small one may not have had the time.
    let has_arrived = first.published + second.published_files > 0;
    assert_eq!(scene.to.join("small").exists(), has_arrived, "what arrived stays");
}

#[test]
fn if_nobody_is_coming_back_for_it_it_is_deleted() {
    let scene = Scene::new();
    scene.postponed_at(30 * MEGA);
    fs::remove_file(scene.big()).unwrap();
    // Nothing else is touched in that folder, and its date has to be that of the original.
    let now = scene.run_with(&Control::new(), None).0;
    assert!(matches!(&now, Ran::Finished(summary) if summary.is_complete()), "{now:?}");
    assert!(contents(&scene.from) == contents(&scene.to));
    let [before, after] = [&scene.from, &scene.to].map(|side| fs::metadata(side.join("inner")));
    assert_eq!(before.unwrap().last_write_time(), after.unwrap().last_write_time());
}

struct Replace;

impl Judge for Replace {
    fn decide(&self, _: &Clash) -> Option<Decision> {
        Some(Decision::Replace)
    }
}

#[test]
fn replacing_a_file_goes_on_too_and_until_then_the_old_one_stays() {
    let scene = Scene::new();
    fs::create_dir_all(scene.inner()).unwrap();
    let there = scene.inner().join("big.iso");
    fs::write(&there, "old").unwrap();
    let (control, progress) = (Control::new(), Progress::default());
    let wanted = Wanted {
        source: &scene.from,
        destination: &scene.to,
        only: None,
        moves: false,
        verify: Verify::Blake3,
        jobs: 1,
    };
    let operation = scene.store().begin(&wanted).unwrap();
    let stop = DoAt(Step::Copied, |file: &Path| {
        if file.ends_with("big.iso") {
            control.postpone();
        }
    });
    let ran = operation.run(&control, &progress, Some(&Replace), &stop);
    assert!(matches!(ran, Ran::Halfway(..)), "{ran:?}");
    assert_eq!(fs::read_to_string(&there).unwrap(), "old");
    let (ran, now) = scene.run_with(&Control::new(), Some(&Replace));
    assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
    assert_eq!(now.kept_bytes, SIZE);
    assert!(contents(&scene.from) == contents(&scene.to));
}

#[test]
fn only_what_was_asked_for_is_tried_again() {
    let scene = Scene::new();
    let hold = |path: PathBuf| File::options().read(true).share_mode(0).open(path).unwrap();
    let held = [scene.big(), scene.from.join("small")].map(hold);
    let (ran, _) = scene.run_with(&Control::new(), None);
    let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
    let mut missing: Vec<_> =
        summary.problems.iter().map(|problem| problem.relative.clone().unwrap()).collect();
    missing.sort();
    assert_eq!(missing, [Path::new("inner").join("big.iso"), "small".into()]);
    drop(held);
    let run_among = |among: &[PathBuf]| {
        let id = scene.store().unfinished().unwrap()[0].id;
        let (control, progress) = (Control::new(), Progress::default());
        let operation = scene.store().resume(id).unwrap();
        operation.run_among(Some(among), None, &control, &progress, None, &Unattended)
    };
    let ran = run_among(&missing[1..]);
    let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
    assert_eq!((summary.published, summary.untried, summary.errors), (1, 1, 0), "{summary:?}");
    assert!(!scene.inner().join("big.iso").exists());
    // A folder counts for everything inside.
    let ran = run_among(&["inner".into()]);
    let Ran::Finished(summary) = ran else { panic!("{ran:?}") };
    assert_eq!((summary.published, summary.confirmed), (1, 1), "{summary:?}");
    scene.assert_all_there();
}

const FOLDER: &str = "FIU_TEST_FOLDER";

/// What the process that gets killed does. On its own it is not a test.
#[test]
fn child() {
    let Some(folder) = env::var_os(FOLDER) else { return };
    let folder = PathBuf::from(folder);
    let (from, to) = (folder.join("from"), folder.join("to"));
    let wanted = Wanted {
        source: &from,
        destination: &to,
        only: None,
        moves: false,
        verify: Verify::Blake3,
        jobs: 2,
    };
    let operation = Store::at(folder.join("state")).begin(&wanted).unwrap();
    operation.run(&Control::new(), &Progress::default(), None, &Unattended);
}

/// The nearest thing to a power cut: nobody gets to say goodbye.
#[test]
fn dying_in_the_middle_of_a_file() {
    let (mut kept, mut most) = (0, 0);
    for round in 0..12 {
        let scene = Scene::new();
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "child"])
            .env(FOLDER, scene.folder.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let begun = Instant::now();
        while !scene.inner().exists() || temporaries(&scene.inner()).is_empty() {
            assert!(begun.elapsed() < Duration::from_secs(20));
            if scene.inner().join("big.iso").exists() {
                break;
            }
        }
        thread::sleep(Duration::from_millis(round * 4));
        let _ = child.kill();
        child.wait().unwrap();
        let left = temporaries(&scene.inner()).len();
        if scene.store().unfinished().unwrap().is_empty() {
            scene.assert_all_there();
            continue;
        }
        let now = scene.finish();
        println!("round {round}: {left} left, it kept {} MiB", now.kept_bytes / MEGA);
        kept += u32::from(now.kept_bytes > 0);
        most = most.max(now.kept_bytes);
    }
    println!("it kept something {kept} times, and at most {} MiB", most / MEGA);
    assert!(kept > 0);
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_disk_that_goes_away_in_the_middle_of_a_file() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        for side in [Side::Destination, Side::Source] {
            let mut disk = VirtualDisk::create(file_system, 200).unwrap();
            let folder = Folder::new();
            let on_disk = disk.root().unwrap().join("photos");
            let (from, to) = match side {
                Side::Source => (on_disk, folder.join("to")),
                Side::Destination => (folder.join("from"), on_disk),
            };
            let mut scene = Scene { folder, from, to, verify: Verify::Blake3 };
            scene.plant();
            // What is still in memory would arrive without its disk.
            disk.unplug().unwrap();
            disk.plug().unwrap();
            let now = disk.root().unwrap().join("photos");
            *(if side == Side::Source { &mut scene.from } else { &mut scene.to }) = now;
            let disk = Mutex::new(disk);
            let (summary, _) = scene.stopped_at(25 * MEGA, |control| {
                control.pause();
                disk.lock().unwrap().unplug().unwrap();
                control.go_on();
            });
            assert_eq!(summary.lost, Some(side), "{summary:?}");
            assert!(summary.problems.is_empty(), "it blamed the files: {summary:?}");
            let mut disk = disk.into_inner().unwrap();
            disk.plug().unwrap();
            let now = disk.root().unwrap().join("photos");
            *(if side == Side::Source { &mut scene.from } else { &mut scene.to }) = now;
            let id = scene.store().unfinished().unwrap()[0].id;
            let progress = Progress::default();
            let operation = scene.store().resume(id).unwrap();
            let ran = operation.run(&Control::new(), &progress, None, &Unattended);
            assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
            assert!(contents(&scene.from) == contents(&scene.to));
            let kept = progress.look().kept_bytes / MEGA;
            println!("{file_system:?}, without its {side:?}: it kept {kept} MiB");
        }
    }
}
