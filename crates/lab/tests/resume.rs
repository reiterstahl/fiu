//! Cuts copies short in every way we can think of, and picks them up again.
#![cfg(windows)]

use fiu_core::checkpoint::{Checkpoint, Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{Progress, Side, Summary, Trouble, Verify};
use fiu_core::operation::{Operation, Ran, Store, Wanted, is_running};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::faults::{CrashAfter, DoAt};
use fiu_lab::folder::{Folder, contents, sample, temporaries};
use std::fs::{self, File, FileTimes};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};
use std::{env, io, thread};

fn wanted<'a>(source: &'a Path, destination: &'a Path, jobs: usize) -> Wanted<'a> {
    Wanted { source, destination, only: None, moves: false, verify: Verify::Blake3, jobs }
}

const FILES: usize = 10;

/// One big enough for its own thread, one read-only, one empty, and folders with old dates.
fn plant(from: &Path) {
    let inner = from.join("inner/deeper");
    fs::create_dir_all(&inner).unwrap();
    fs::create_dir(from.join("empty")).unwrap();
    for number in 0..FILES - 3 {
        let folder = from.join(["", "inner", "inner/deeper"][number % 3]);
        fs::write(folder.join(format!("{number}.bin")), sample(number * 5000 + 1)).unwrap();
    }
    fs::write(inner.join("nothing"), "").unwrap();
    fs::write(from.join("big.bin"), sample((9 << 20) + 5)).unwrap();
    let read_only = from.join("inner/read only");
    fs::write(&read_only, "content").unwrap();
    let mut permissions = fs::metadata(&read_only).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&read_only, permissions).unwrap();
    let old = SystemTime::now() - Duration::from_secs(400 * 24 * 3600);
    for name in ["inner/deeper", "inner", "empty", ""] {
        let times = FileTimes::new().set_created(old).set_modified(old);
        // Writing attributes, on something that may be a folder.
        let options = File::options().access_mode(0x100).custom_flags(0x0200_0000).clone();
        options.open(from.join(name)).unwrap().set_times(times).unwrap();
    }
}

/// Windows' own function for deleting folders refuses read-only files in some file systems.
fn unprotect(root: &Path) {
    assert!(
        Command::new("attrib").args(["-r", "/s"]).arg(root.join("*")).status().unwrap().success()
    );
}

struct Scene {
    folder: Folder,
    from: PathBuf,
    to: PathBuf,
}

impl Scene {
    fn new() -> Self {
        let folder = Folder::new();
        let (from, to) = (folder.join("from"), folder.join("to"));
        plant(&from);
        Self { folder, from, to }
    }

    fn store(&self) -> Store {
        store(self.folder.path())
    }

    fn begin(&self, jobs: usize) -> Operation {
        self.store().begin(&wanted(&self.from, &self.to, jobs)).unwrap()
    }

    /// Picks up the only one there is.
    fn pick_up(&self) -> Operation {
        pick_up(&self.store())
    }

    /// Copies until a step has gone by so many times, and stops in an orderly way.
    fn stopped_after(&self, files: usize) -> Summary {
        let (control, left) = (Control::new(), AtomicUsize::new(files));
        let press = DoAt(Step::Published, |_: &Path| {
            if left.fetch_sub(1, Ordering::Relaxed) == 1 {
                control.cancel();
            }
        });
        let ran = self.begin(1).run(&control, &Progress::default(), None, &press);
        let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
        assert!(summary.cancelled);
        summary
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        unprotect(self.folder.path());
    }
}

fn store(folder: &Path) -> Store {
    Store::at(folder.join("state"))
}

fn pick_up(store: &Store) -> Operation {
    let unfinished = store.unfinished().unwrap();
    assert_eq!(unfinished.len(), 1, "{unfinished:?}");
    store.resume(unfinished[0].id).unwrap()
}

fn run(operation: Operation) -> Ran {
    operation.run(&Control::new(), &Progress::default(), None, &Unattended)
}

#[track_caller]
fn finished(ran: Ran) -> Summary {
    let Ran::Finished(summary) = ran else { panic!("{ran:?}") };
    summary
}

/// Nothing lost, nothing twice, nothing of ours left behind.
#[track_caller]
fn assert_all_there(from: &Path, to: &Path, summary: &Summary) {
    assert!(summary.is_complete(), "{summary:?}");
    assert_eq!(summary.published + summary.confirmed, FILES as u64, "{summary:?}");
    assert!(contents(from) == contents(to), "{summary:?}");
    for name in ["", "empty", "inner", "inner/deeper", "inner/read only"] {
        let [before, after] = [from, to].map(|side| fs::metadata(side.join(name)).unwrap());
        assert_eq!(before.last_write_time(), after.last_write_time(), "{name:?}");
        assert_eq!(before.creation_time(), after.creation_time(), "{name:?}");
        assert_eq!(before.file_attributes(), after.file_attributes(), "{name:?}");
    }
}

/// Whatever has its final name is whole, at any moment.
#[track_caller]
fn assert_nothing_halfway(from: &Path, to: &Path) {
    if !to.exists() {
        return;
    }
    let expected = contents(from);
    for (path, content) in contents(to) {
        let name = path.file_name().unwrap().to_str().unwrap();
        if !name.starts_with(".fiu-") {
            assert!(expected.get(&path) == Some(&content), "{} is not whole", path.display());
        }
    }
}

const FOLDER: &str = "FIU_TEST_FOLDER";
const JOBS: &str = "FIU_TEST_JOBS";
const STEPS: &str = "FIU_TEST_STEPS";

/// What the processes that get killed do. On its own it is not a test.
#[test]
fn child() {
    let Some(folder) = env::var_os(FOLDER) else { return };
    let number = |name| env::var(name).unwrap().parse().unwrap();
    let folder = PathBuf::from(folder);
    let operation = store(&folder)
        .begin(&wanted(&folder.join("from"), &folder.join("to"), number(JOBS)))
        .unwrap();
    let crash = CrashAfter(AtomicUsize::new(number(STEPS)));
    finished(operation.run(&Control::new(), &Progress::default(), None, &crash));
}

fn in_another_process(scene: &Scene, jobs: usize, steps: usize) -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--exact", "child"])
        .env(FOLDER, scene.folder.path())
        .env(JOBS, jobs.to_string())
        .env(STEPS, steps.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    command
}

/// Dies at each step of a copy, dies again when picking it up, and then gets to the end.
fn die_at_every_step(jobs: usize) {
    let mut deaths = 0;
    for steps in 0..FILES * Step::ALL.len() {
        let scene = Scene::new();
        for steps in [steps, steps / 2] {
            if !in_another_process(&scene, jobs, steps).status().unwrap().success() {
                deaths += 1;
            }
            assert_nothing_halfway(&scene.from, &scene.to);
        }
        if !scene.store().unfinished().unwrap().is_empty() {
            assert_all_there(&scene.from, &scene.to, &finished(run(scene.pick_up())));
        }
        assert!(contents(&scene.from) == contents(&scene.to), "after {steps} steps");
        assert!(scene.store().unfinished().unwrap().is_empty());
    }
    println!("{jobs} at a time: it died {deaths} times");
    // At least once for each step. How often it also dies the second time depends on the machine.
    assert!(deaths >= FILES * Step::ALL.len());
}

#[test]
fn dying_at_every_step_one_at_a_time() {
    die_at_every_step(1);
}

#[test]
fn dying_at_every_step_four_at_a_time() {
    die_at_every_step(4);
}

/// The steps are chosen by us, and a power cut is not. This one falls anywhere.
#[test]
fn dying_at_any_moment() {
    let (mut deaths, mut random) = (0, 0x2545_F491_4F6C_DD1D_u64);
    while deaths < 100 {
        let scene = Scene::new();
        // A little more time each round: a slow machine has to be able to get somewhere.
        for round in 1.. {
            assert!(round < 60, "it never gets to the end");
            let mut child = in_another_process(&scene, 4, usize::MAX).spawn().unwrap();
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            thread::sleep(Duration::from_millis(random % (100 * round)));
            // If it had already finished there is nobody to kill.
            let _ = child.kill();
            let died = !child.wait().unwrap().success();
            assert_nothing_halfway(&scene.from, &scene.to);
            if !died {
                break;
            }
            deaths += 1;
        }
        assert!(contents(&scene.from) == contents(&scene.to));
        assert!(scene.store().unfinished().unwrap().is_empty());
    }
}

#[test]
fn what_was_confirmed_is_not_copied_nor_read_again() {
    let scene = Scene::new();
    let before = scene.stopped_after(4);
    assert_eq!(before.published, 4);
    // Keeping them all to ourselves shows that nobody opens them.
    let held: Vec<_> = contents(&scene.to)
        .into_iter()
        .filter(|(_, content)| content.is_some())
        .map(|(path, _)| {
            File::options()
                .access_mode(0x8000_0000)
                .share_mode(0)
                .open(scene.to.join(path))
                .unwrap()
        })
        .collect();
    assert_eq!(held.len(), 4);
    let summary = finished(run(scene.pick_up()));
    drop(held);
    assert_eq!(summary.confirmed, 4);
    assert_all_there(&scene.from, &scene.to, &summary);
}

#[test]
fn a_settled_entry_does_not_vouch_for_other_streams() {
    for missing in [true, false] {
        let scene = Scene::new();
        let file = "0.bin";
        let notes = "0.bin:notes";
        fs::write(scene.from.join(notes), "first").unwrap();
        let busy = File::options().append(true).open(scene.from.join("inner/1.bin")).unwrap();
        let ran = run(scene.begin(1));
        assert!(matches!(ran, Ran::Halfway(_, None)));
        drop(busy);
        let to = scene.to.join(file);
        let written = fs::metadata(&to).unwrap().modified().unwrap();
        if missing {
            fs::remove_file(scene.to.join(notes)).unwrap();
        } else {
            fs::write(scene.to.join(notes), "other").unwrap();
        }
        File::options().write(true).open(&to).unwrap().set_modified(written).unwrap();
        let summary = finished(run(scene.pick_up()));
        assert_eq!((summary.conflicts, summary.errors), (1, 0), "{summary:?}");
        assert_eq!(fs::read(scene.from.join(notes)).unwrap(), b"first");
    }
}

/// Everything that is downloaded has a note that says so. It is no reason to read all of it again,
/// nor to need it for ourselves.
fn a_note_does_not_make_it_be_read_again(scene: &Scene, stripped: u64) {
    let file = "0.bin";
    fs::write(scene.from.join("0.bin:notes"), "first").unwrap();
    fs::write(scene.from.join("0.bin:Zone.Identifier"), "[ZoneTransfer]").unwrap();
    let busy = File::options().append(true).open(scene.from.join("inner/1.bin")).unwrap();
    let ran = run(scene.begin(1));
    let Ran::Halfway(before, None) = ran else { panic!("{ran:?}") };
    assert_eq!((before.errors, before.stripped), (1, stripped), "{before:?}");
    drop(busy);

    // Whoever tried to read the main content of the copy could not. And the original is in use.
    let mut options = File::options();
    let held = options.access_mode(0x8000_0000).share_mode(0).open(scene.to.join(file)).unwrap();
    let in_use = File::options().append(true).open(scene.from.join(file)).unwrap();
    let summary = finished(run(scene.pick_up()));
    drop((held, in_use));
    assert_eq!((summary.conflicts, summary.errors), (0, 0), "{summary:?}");
    assert_eq!((summary.published, summary.stripped), (1, stripped), "{summary:?}");
}

#[test]
fn a_note_on_what_was_confirmed_is_checked_alone() {
    let scene = Scene::new();
    a_note_does_not_make_it_be_read_again(&scene, 0);
    assert_eq!(fs::read(scene.to.join("0.bin:notes")).unwrap(), b"first");
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_note_that_does_not_fit_there_is_told_again() {
    let disk = VirtualDisk::create(FileSystem::ExFat, 64).unwrap();
    let mut scene = Scene::new();
    scene.to = disk.root().unwrap().join("to");
    a_note_does_not_make_it_be_read_again(&scene, 1);
}

#[test]
fn what_changed_in_the_meantime_is_respected() {
    let scene = Scene::new();
    scene.stopped_after(FILES - 1);
    let arrived: Vec<_> = contents(&scene.to)
        .into_iter()
        .filter(|(path, content)| content.is_some() && !path.ends_with("read only"))
        .map(|(path, _)| path)
        .collect();
    // Somebody worked on a copy, went on working on an original, and deleted another copy.
    let [edited, outdated, deleted] = [&arrived[0], &arrived[1], &arrived[2]];
    fs::write(scene.to.join(edited), "edited").unwrap();
    let old = fs::read(scene.from.join(outdated)).unwrap();
    fs::write(scene.from.join(outdated), "newer").unwrap();
    fs::remove_file(scene.to.join(deleted)).unwrap();

    let summary = finished(run(scene.pick_up()));
    assert_eq!((summary.published, summary.conflicts, summary.errors), (2, 2, 0), "{summary:?}");
    assert!(summary.problems.iter().all(|problem| matches!(problem.trouble, Trouble::Exists)));
    assert_eq!(fs::read_to_string(scene.to.join(edited)).unwrap(), "edited");
    assert!(fs::read(scene.to.join(outdated)).unwrap() == old);
    assert!(scene.to.join(deleted).exists());
}

/// A drive may say that it saved something and lose it in a power cut. The dates would look fine.
#[test]
fn the_last_moments_before_an_abrupt_end_are_compared_again() {
    let scene = Scene::new();
    let status = in_another_process(&scene, 1, FILES * Step::ALL.len() - 1).status().unwrap();
    assert!(!status.success());
    let victim = contents(&scene.to)
        .into_iter()
        .find(|(_, content)| content.as_ref().is_some_and(|content| content.len() > 1000))
        .map(|(path, _)| scene.to.join(path))
        .unwrap();
    let written = fs::metadata(&victim).unwrap().modified().unwrap();
    let mut content = fs::read(&victim).unwrap();
    content[500] ^= 1;
    fs::write(&victim, &content).unwrap();
    File::options().write(true).open(&victim).unwrap().set_modified(written).unwrap();

    let summary = finished(run(scene.pick_up()));
    assert_eq!((summary.conflicts, summary.errors), (1, 0), "{summary:?}");
    assert!(summary.problems[0].path.ends_with(victim.file_name().unwrap()), "{summary:?}");
    assert!(fs::read(&victim).unwrap() == content, "nobody asked to replace it");
}

#[test]
fn what_failed_is_tried_again() {
    let scene = Scene::new();
    let busy = File::options().append(true).open(scene.from.join("0.bin")).unwrap();
    let ran = run(scene.begin(4));
    let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
    assert_eq!((summary.published, summary.errors), (FILES as u64 - 1, 1));
    drop(busy);
    let operation = scene.begin(4);
    assert!(operation.is_resumed(), "the same request should go on with it");
    assert_all_there(&scene.from, &scene.to, &finished(run(operation)));
}

#[test]
fn two_at_the_same_time_do_not_touch_the_same_copy() {
    let scene = Scene::new();
    let first = scene.begin(1);
    let second = scene.store().begin(&wanted(&scene.from, &scene.to, 1));
    assert!(is_running(&second.err().unwrap()));
    assert!(is_running(&scene.store().forget(first.id()).unwrap_err()));
    finished(run(first));
}

/// Pulls a disk once so many files have been published. Meanwhile everybody else waits, or they could
/// finish the rest before it is gone.
struct Pull<'a> {
    disk: &'a Mutex<VirtualDisk>,
    left: AtomicUsize,
}

impl Checkpoint for Pull<'_> {
    fn reached(&self, step: Step, _: &Path) -> io::Result<()> {
        let mut disk = self.disk.lock().unwrap();
        if step == Step::Published && self.left.fetch_sub(1, Ordering::Relaxed) == 1 {
            disk.unplug()?;
        }
        Ok(())
    }
}

/// The letter goes to another disk in the meantime.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn the_right_disk_is_waited_for_whatever_its_letter() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        for side in [Side::Destination, Side::Source] {
            let folder = Folder::new();
            let disk = VirtualDisk::create(file_system, 64).unwrap();
            let root = disk.root().unwrap();
            let (mut from, mut to) = (folder.join("from"), folder.join("to"));
            *(if side == Side::Source { &mut from } else { &mut to }) = root.join("photos");
            plant(&from);
            let disk = Mutex::new(disk);
            let pull = Pull { disk: &disk, left: AtomicUsize::new(4) };
            let store = store(folder.path());
            let operation = store.begin(&wanted(&from, &to, 2)).unwrap();
            let progress = Progress::default();
            let ran = operation.run(&Control::new(), &progress, None, &pull);
            println!("{file_system:?}, {side:?}: {ran:?}");
            assert_eq!(progress.look().left_bytes, 0, "it gave up on what was missing");
            let Ran::Halfway(summary, None) = ran else { panic!() };
            assert_eq!(summary.lost, Some(side));
            assert!(summary.problems.is_empty(), "it blamed the files");

            // Another disk takes the letter, even with a folder of the same name.
            let impostor = VirtualDisk::create(file_system, 64).unwrap();
            if impostor.root().unwrap() != root {
                impostor.set_letter(root.to_str().unwrap().chars().next().unwrap()).unwrap();
            }
            fs::create_dir(root.join("photos")).unwrap();
            let ran = run(pick_up(&store));
            assert!(matches!(ran, Ran::Missing(missing) if missing == side), "{ran:?}");
            assert!(contents(&root.join("photos")).is_empty(), "it wrote on another disk");

            // The right one comes back with another letter.
            let mut disk = disk.into_inner().unwrap();
            disk.plug().unwrap();
            let now = disk.root().unwrap().join("photos");
            assert_ne!(now, root.join("photos"));
            let summary = finished(run(pick_up(&store)));
            *(if side == Side::Source { &mut from } else { &mut to }) = now;
            assert!(summary.is_complete() && summary.confirmed >= 1, "{summary:?}");
            assert_eq!(summary.published + summary.confirmed, FILES as u64);
            assert!(contents(&from) == contents(&to));
            assert!(contents(&root.join("photos")).is_empty());
            assert!(temporaries(&to).is_empty());
            unprotect(folder.path());
        }
    }
}

#[test]
#[ignore = "asks Windows who keeps it awake: elevated, -- --ignored"]
fn the_computer_stays_awake_only_while_copying() {
    let ours = || {
        let out = Command::new("powercfg").arg("/requests").output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let me = env::current_exe().unwrap();
        String::from_utf8_lossy(&out.stdout).contains(me.file_name().unwrap().to_str().unwrap())
    };
    let scene = Scene::new();
    let during = AtomicBool::new(false);
    let look = DoAt(Step::Copied, |_: &Path| during.store(ours(), Ordering::Relaxed));
    finished(scene.begin(1).run(&Control::new(), &Progress::default(), None, &look));
    assert!(during.into_inner());
    assert!(!ours());
}
