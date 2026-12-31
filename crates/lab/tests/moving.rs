//! Moves things and tries to make Fiu lose one. Whatever happens, every original has to be whole
//! somewhere.
#![cfg(windows)]

use fiu_core::checkpoint::{Checkpoint, Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{
    Clash, Decision, Judge, Naming, Progress, Rejection, Side, Stay, Summary, Trouble, Verify,
};
use fiu_core::operation::{Operation, Ran, Store, Wanted};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::faults::{CrashAfter, DoAt};
use fiu_lab::folder::{Folder, contents, sample, temporaries};
use fiu_lab::share::Share;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, FileTimes};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};
use std::{env, thread};

const WHY: &str = "creates virtual disks and shares: FIU_LAB=1, elevated, -- --ignored";
const FILES: u64 = 8;

type Contents = BTreeMap<PathBuf, Option<Vec<u8>>>;

/// Several folders, one of them empty, with old dates, and files of every kind.
fn plant(from: &Path) -> Contents {
    fs::create_dir_all(from.join("inner/deeper")).unwrap();
    fs::create_dir(from.join("empty")).unwrap();
    for (number, name) in
        ["a.txt", "b.txt", "inner/c.txt", "inner/deeper/d.txt", "inner/nothing"].iter().enumerate()
    {
        fs::write(from.join(name), sample(number * 7000 % 28_000)).unwrap();
    }
    fs::write(from.join("inner/medium.bin"), sample((3 << 20) + 1)).unwrap();
    fs::write(from.join("big.bin"), sample((17 << 20) + 5)).unwrap();
    let read_only = from.join("inner/read only");
    fs::write(&read_only, "content").unwrap();
    let mut permissions = fs::metadata(&read_only).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&read_only, permissions).unwrap();
    let old = old();
    for name in ["inner/deeper", "inner", "empty", ""] {
        let times = FileTimes::new().set_created(old).set_modified(old);
        // Writing attributes, on something that may be a folder.
        let options = File::options().access_mode(0x100).custom_flags(0x0200_0000).clone();
        options.open(from.join(name)).unwrap().set_times(times).unwrap();
    }
    contents(from)
}

fn old() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000)
}

struct Scene {
    folder: Folder,
    from: PathBuf,
    to: PathBuf,
    /// Everything that there was.
    all: Contents,
    only: Option<Vec<OsString>>,
}

impl Scene {
    /// The destination is in the same drive, unless somebody gives another one.
    fn new(to: Option<&Path>) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let folder = Folder::new();
        let from = folder.join("from");
        let to = match to {
            Some(root) => root.join(format!("to {}", NEXT.fetch_add(1, Ordering::Relaxed))),
            None => folder.join("to"),
        };
        let all = plant(&from);
        Self { folder, from, to, all, only: None }
    }

    fn store(&self) -> Store {
        Store::at(self.folder.join("state"))
    }

    fn begin(&self) -> Operation {
        let wanted = Wanted {
            source: &self.from,
            destination: &self.to,
            only: self.only.clone(),
            moves: true,
            // It does not matter what somebody says.
            verify: Verify::None,
            jobs: 2,
        };
        self.store().begin(&wanted).unwrap()
    }

    fn run_with(&self, judge: Option<&dyn Judge>, checkpoint: &dyn Checkpoint) -> Ran {
        self.begin().run(&Control::new(), &Progress::default(), judge, checkpoint)
    }

    fn run(&self) -> Ran {
        self.run_with(None, &Unattended)
    }

    fn pending(&self) -> usize {
        self.store().unfinished().unwrap().len()
    }

    /// Wherever it was cut, each file is whole in one place or the other.
    #[track_caller]
    fn assert_nothing_lost(&self) {
        for (name, content) in self.all.iter().filter(|(_, content)| content.is_some()) {
            let [from, to] = [&self.from, &self.to].map(|side| fs::read(side.join(name)).ok());
            assert!(from == *content || to == *content, "{} is lost", name.display());
            assert!(from.is_none() || from == *content, "{} is damaged", name.display());
            assert!(to.is_none() || to == *content, "{} is halfway", name.display());
        }
    }

    #[track_caller]
    fn assert_moved(&self) {
        assert!(!self.from.exists(), "{:?}", contents(&self.from).keys());
        assert!(contents(&self.to) == self.all, "{:?}", contents(&self.to).keys());
        assert_eq!(self.pending(), 0);
        for name in ["", "inner", "inner/deeper", "empty"] {
            let found = fs::metadata(self.to.join(name)).unwrap();
            assert_eq!(found.modified().unwrap(), old(), "{name:?}");
            assert_eq!(found.created().unwrap(), old(), "{name:?}");
        }
        assert!(fs::metadata(self.to.join("inner/read only")).unwrap().permissions().readonly());
    }

    #[track_caller]
    fn assert_nothing_deleted(&self) {
        assert!(contents(&self.from) == self.all, "{:?}", contents(&self.from).keys());
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        for side in [&self.from, &self.to] {
            if side.exists() {
                // Windows' own function for deleting folders refuses read-only files in some file
                // systems.
                let _ = Command::new("attrib").args(["-r", "/s"]).arg(side.join("*")).status();
            }
        }
        let _ = fs::remove_dir_all(&self.to);
    }
}

#[track_caller]
fn finished(ran: Ran) -> Summary {
    let Ran::Finished(summary) = ran else { panic!("{ran:?}") };
    summary
}

#[track_caller]
fn halfway(ran: Ran) -> Summary {
    let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
    summary
}

/// Opens it so that nobody else can.
fn hold(path: &Path) -> File {
    File::options().read(true).share_mode(0).open(path).unwrap()
}

struct Always(Decision, Mutex<Vec<PathBuf>>);

impl Judge for Always {
    fn decide(&self, clash: &Clash) -> Option<Decision> {
        self.1.lock().unwrap().push(clash.path.to_owned());
        Some(self.0)
    }
}

fn always(decision: Decision) -> Always {
    Always(decision, Mutex::default())
}

// ---- Inside one drive

#[test]
fn inside_a_drive_only_the_name_changes() {
    let scene = Scene::new(None);
    let before = fs::metadata(scene.from.join("big.bin")).unwrap();
    let summary = finished(scene.run());
    assert!(summary.is_complete() && summary.renamed, "{summary:?}");
    assert_eq!((summary.published, summary.removed, summary.compared), (1, 0, 0));
    scene.assert_moved();
    let after = fs::metadata(scene.to.join("big.bin")).unwrap();
    assert_eq!(before.creation_time(), after.creation_time());
}

#[test]
fn a_selection_leaves_the_rest_where_it_was() {
    let mut scene = Scene::new(None);
    scene.only = Some(vec!["inner".into(), "a.txt".into()]);
    fs::create_dir(&scene.to).unwrap();
    let summary = finished(scene.run());
    assert!(summary.is_complete(), "{summary:?}");
    let left: Vec<_> = contents(&scene.from).into_keys().collect();
    assert_eq!(left, ["b.txt", "big.bin", "empty"].map(PathBuf::from));
    assert_eq!(contents(&scene.to).len(), scene.all.len() - left.len());
    scene.assert_nothing_lost();
}

#[test]
fn two_folders_become_one_and_nobody_is_replaced_without_asking() {
    for decision in [
        None,
        Some(Decision::Skip),
        Some(Decision::Replace),
        Some(Decision::KeepBoth(Naming::Underscore)),
    ] {
        let scene = Scene::new(None);
        fs::create_dir_all(scene.to.join("inner")).unwrap();
        fs::write(scene.to.join("inner/c.txt"), "mine").unwrap();
        fs::write(scene.to.join("inner/other"), "other").unwrap();
        let judge = decision.map(always);
        let judge = judge.as_ref().map(|judge| judge as &dyn Judge);
        let summary = finished(scene.run_with(judge, &Unattended));
        let read = |path: &Path| fs::read(path).ok();
        let original = scene.all[Path::new("inner/c.txt")].clone();
        let [stays, arrives] = [&scene.from, &scene.to].map(|side| read(&side.join("inner/c.txt")));
        let mine = Some(b"mine".to_vec());
        match decision {
            None | Some(Decision::Skip) => {
                assert_eq!((stays, arrives), (original, mine));
                assert_eq!(summary.conflicts, u64::from(decision.is_none()));
                // Only that one, and the folder that holds it.
                assert_eq!(contents(&scene.from).len(), 2, "{:?}", contents(&scene.from).keys());
            }
            Some(Decision::Replace) => {
                assert_eq!((stays, arrives), (None, original));
                assert!(!scene.from.exists());
            }
            Some(Decision::KeepBoth(_)) => {
                assert_eq!((stays, arrives), (None, mine));
                assert!(read(&scene.to.join("inner/c_001.txt")) == original);
                assert!(!scene.from.exists());
            }
        }
        assert_eq!(fs::read_to_string(scene.to.join("inner/other")).unwrap(), "other");
        assert_eq!(scene.pending(), 0);
    }
}

#[test]
fn what_is_in_use_stays_and_can_be_tried_again() {
    let mut scene = Scene::new(None);
    scene.only = Some(vec!["a.txt".into(), "b.txt".into()]);
    fs::create_dir(&scene.to).unwrap();
    let held = hold(&scene.from.join("a.txt"));
    let summary = halfway(scene.run());
    assert_eq!((summary.published, summary.errors), (1, 1), "{summary:?}");
    assert!(scene.from.join("a.txt").exists());
    drop(held);
    let summary = finished(scene.run());
    assert!(summary.is_complete(), "{summary:?}");
    assert!(scene.to.join("a.txt").exists() && scene.to.join("b.txt").exists());
    scene.assert_nothing_lost();
}

#[test]
fn what_makes_no_sense_touches_nothing() {
    let mut scene = Scene::new(None);
    for (to, reason) in [
        (scene.from.join("inner/new"), Rejection::Overlap),
        (scene.from.clone(), Rejection::Overlap),
        (scene.from.join("a.txt"), Rejection::Overlap),
    ] {
        scene.to = to;
        let summary = finished(scene.run());
        assert_eq!(summary.rejected.as_ref().map(|it| it.1), Some(reason), "{summary:?}");
        scene.assert_nothing_deleted();
    }
    // A file over itself.
    scene.to = scene.from.clone();
    scene.only = Some(vec!["a.txt".into()]);
    finished(scene.run());
    scene.assert_nothing_deleted();
}

// ---- Between two drives

const DRIVES: [FileSystem; 2] = [FileSystem::Ntfs, FileSystem::ExFat];

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn between_drives_the_originals_go_last() {
    for file_system in DRIVES {
        let disk = VirtualDisk::create(file_system, 400).expect(WHY);
        let root = disk.root().unwrap();

        // Everything goes well.
        let scene = Scene::new(Some(&root));
        let order = Mutex::new(Vec::new());
        let note = Notes(&order);
        let summary = finished(scene.run_with(None, &note));
        assert!(summary.is_complete() && !summary.renamed, "{summary:?}");
        assert_eq!((summary.published, summary.removed), (FILES, FILES));
        assert_eq!(summary.compared, FILES);
        scene.assert_moved();
        let order = order.into_inner().unwrap();
        let first = order.iter().position(|step| *step == Step::Leaving).unwrap();
        assert!(!order[first..].contains(&Step::Published), "it deleted too soon: {order:?}");

        // One is in use: nobody goes until it arrives.
        let scene = Scene::new(Some(&root));
        let held = hold(&scene.from.join("inner/c.txt"));
        let summary = halfway(scene.run());
        assert_eq!((summary.errors, summary.removed), (1, 0), "{summary:?}");
        drop(held);
        scene.assert_nothing_deleted();
        let summary = finished(scene.run());
        assert_eq!(summary.removed, FILES, "{summary:?}");
        scene.assert_moved();

        // A selection, next to others that nobody mentioned.
        let mut scene = Scene::new(Some(&root));
        scene.only = Some(vec!["inner".into(), "a.txt".into()]);
        let summary = finished(scene.run());
        assert!(summary.is_complete(), "{summary:?}");
        let left: Vec<_> = contents(&scene.from).into_keys().collect();
        assert_eq!(left, ["b.txt", "big.bin", "empty"].map(PathBuf::from));
        scene.assert_nothing_lost();

        // A file on its own.
        let mut scene = Scene::new(Some(&root));
        let from = scene.from.clone();
        (scene.from, scene.to) = (from.join("a.txt"), scene.to.join("new.txt"));
        let summary = finished(scene.run());
        assert_eq!((summary.published, summary.removed), (1, 1), "{summary:?}");
        assert!(!scene.from.exists());
        assert_eq!(fs::read(&scene.to).unwrap(), scene.all[Path::new("a.txt")].clone().unwrap());
        fs::remove_file(&scene.to).unwrap();
        scene.from = from;
    }
}

struct Notes<'a>(&'a Mutex<Vec<Step>>);

impl Checkpoint for Notes<'_> {
    fn reached(&self, step: Step, _: &Path) -> std::io::Result<()> {
        self.0.lock().unwrap().push(step);
        Ok(())
    }
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn an_original_with_something_odd_stays() {
    for file_system in DRIVES {
        let disk = VirtualDisk::create(file_system, 400).expect(WHY);
        let root = disk.root().unwrap();

        // Somebody writes in one, deletes the copy of another, and adds a third.
        let scene = Scene::new(Some(&root));
        let once = AtomicBool::new(false);
        let meddle = DoAt(Step::Leaving, |_: &Path| {
            if !once.swap(true, Ordering::Relaxed) {
                fs::write(scene.from.join("inner/c.txt"), "changed").unwrap();
                fs::remove_file(scene.to.join("inner/deeper/d.txt")).unwrap();
                fs::write(scene.from.join("inner/deeper/new"), "new").unwrap();
            }
        });
        let summary = halfway(scene.run_with(None, &meddle));
        assert_eq!(summary.removed, FILES - 2, "{summary:?}");
        assert_eq!(fs::read_to_string(scene.from.join("inner/c.txt")).unwrap(), "changed");
        assert_eq!(fs::read_to_string(scene.from.join("inner/deeper/new")).unwrap(), "new");
        let d = Path::new("inner/deeper/d.txt");
        assert!(fs::read(scene.from.join(d)).ok() == scene.all[d]);
        let changed = |problem: &&std::sync::Arc<fiu_core::copy::Problem>| {
            matches!(problem.trouble, Trouble::Stays(Stay::Changed))
        };
        assert_eq!(summary.problems.iter().filter(changed).count(), 3, "{summary:?}");
        // The next time it finds two versions of one, and that is for somebody to decide.
        let summary = finished(scene.run());
        assert_eq!((summary.conflicts, summary.removed), (1, 0), "{summary:?}");
        assert_eq!(fs::read_to_string(scene.from.join("inner/c.txt")).unwrap(), "changed");
        assert!(fs::read(scene.to.join(d)).ok() == scene.all[d]);

        // Those that somebody chose to leave, and links.
        let scene = Scene::new(Some(&root));
        fs::create_dir_all(scene.to.join("inner")).unwrap();
        fs::write(scene.to.join("inner/c.txt"), "mine").unwrap();
        let target = scene.folder.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("far"), "far").unwrap();
        let link = scene.from.join("link");
        let made = Command::new("cmd").args(["/c", "mklink", "/j"]).args([&link, &target]).output();
        assert!(made.unwrap().status.success());
        let summary = finished(scene.run_with(Some(&always(Decision::Skip)), &Unattended));
        let counts = (summary.skipped, summary.links, summary.errors, summary.removed);
        assert_eq!(counts, (1, 1, 1, FILES - 1), "{summary:?}");
        assert_eq!(fs::read_to_string(target.join("far")).unwrap(), "far");
        fs::remove_dir(&link).unwrap();
        assert_eq!(
            contents(&scene.from).into_keys().collect::<Vec<_>>(),
            ["inner", "inner/c.txt"].map(PathBuf::from)
        );

        // Both.
        let scene = Scene::new(Some(&root));
        fs::create_dir_all(scene.to.join("inner")).unwrap();
        fs::write(scene.to.join("inner/c.txt"), "mine").unwrap();
        let summary = finished(
            scene.run_with(Some(&always(Decision::KeepBoth(Naming::default()))), &Unattended),
        );
        assert_eq!(summary.removed, FILES, "{summary:?}");
        assert!(!scene.from.exists());
        assert_eq!(fs::read_to_string(scene.to.join("inner/c.txt")).unwrap(), "mine");
        let new = fs::read(scene.to.join("inner/c (2).txt")).ok();
        assert!(new == scene.all[Path::new("inner/c.txt")]);

        // What a drive cannot keep is not lost with the original.
        let scene = Scene::new(Some(&root));
        let stream = |name: &str| format!("{}:{name}", scene.from.join("a.txt").display());
        fs::write(stream("notes"), "notes").unwrap();
        let mark = format!("{}:Zone.Identifier", scene.from.join("b.txt").display());
        fs::write(mark, "[ZoneTransfer]").unwrap();
        let summary = finished(scene.run());
        let keeps = file_system == FileSystem::Ntfs;
        assert_eq!(summary.removed, FILES - u64::from(!keeps), "{summary:?}");
        assert_eq!(scene.from.exists(), !keeps);
        if keeps {
            let there = format!("{}:notes", scene.to.join("a.txt").display());
            assert_eq!(fs::read_to_string(there).unwrap(), "notes");
        } else {
            assert_eq!(fs::read_to_string(stream("notes")).unwrap(), "notes");
            let trouble = &summary.problems[0].trouble;
            assert!(matches!(trouble, Trouble::Stays(Stay::HasMore)), "{summary:?}");
        }
    }
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn an_original_stays_while_somebody_can_write_in_its_copy() {
    for file_system in DRIVES {
        let disk = VirtualDisk::create(file_system, 400).expect(WHY);
        let scene = Scene::new(Some(&disk.root().unwrap()));
        let name = "inner/c.txt";

        // It has not written anything yet, so size and date say that nothing changed. It shares
        // everything, so only what Fiu asks for can keep the two apart.
        let writer = Mutex::new(None);
        let meddle = DoAt(Step::Leaving, |from: &Path| {
            if from.ends_with("c.txt") {
                let copy = File::options().write(true).open(scene.to.join(name)).unwrap();
                *writer.lock().unwrap() = Some(copy);
            }
        });
        let summary = halfway(scene.run_with(None, &meddle));
        assert_eq!((summary.errors, summary.removed), (1, FILES - 1), "{summary:?}");
        assert!(fs::read(scene.from.join(name)).ok() == scene.all[Path::new(name)]);

        // Once it lets go, the original can leave.
        drop(writer);
        let summary = finished(scene.run());
        assert_eq!(summary.removed, 1, "{summary:?}");
        scene.assert_moved();
    }
}

#[test]
fn child() {
    let Ok(place) = env::var("FIU_MOVE") else { return };
    let mut parts = place.split('|');
    let mut next = || parts.next().unwrap().to_owned();
    let (state, steps) = (next(), next().parse().unwrap());
    let store = Store::at(state.into());
    let id = store.unfinished().unwrap()[0].id;
    let crash = CrashAfter(AtomicUsize::new(steps));
    let ran = store.resume(id).unwrap().run(&Control::new(), &Progress::default(), None, &crash);
    finished(ran);
}

fn in_another_process(scene: &Scene, steps: usize) -> bool {
    // It writes down what has to be done, and nobody does it yet.
    drop(scene.begin());
    let place = format!("{}|{steps}", scene.folder.join("state").display());
    let mut child = Command::new(env::current_exe().unwrap());
    let out = child.args(["--exact", "child"]).env("FIU_MOVE", place).output().unwrap();
    out.status.success()
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn dying_at_any_step_never_loses_a_file() {
    const AT_ONCE: usize = 4;
    thread::scope(|scope| {
        for file_system in DRIVES {
            scope.spawn(move || {
                let disk = VirtualDisk::create(file_system, 800).expect(WHY);
                let root = &disk.root().unwrap();
                // Windows takes its time to look at each process that dies.
                thread::scope(|scope| {
                    for first in 0..AT_ONCE {
                        scope.spawn(move || {
                            let last =
                                (first..).step_by(AT_ONCE).find(|&steps| survives(root, steps));
                            println!("{file_system:?}: it has less than {last:?} steps");
                            assert!(last.unwrap() as u64 > FILES * 5);
                        });
                    }
                });
            });
        }
    });
}

/// Moves everything, dying after so many steps, and goes on. Whether it had no time to die.
fn survives(root: &Path, steps: usize) -> bool {
    let scene = Scene::new(Some(root));
    let mut deaths = 0;
    while !in_another_process(&scene, steps) {
        scene.assert_nothing_lost();
        deaths += 1;
        // Some of them die again on their way back.
        if deaths == 2 || steps.is_multiple_of(3) {
            assert!(finished(scene.run()).is_complete());
            break;
        }
    }
    scene.assert_moved();
    for folder in ["", "inner", "inner/deeper"] {
        assert!(temporaries(&scene.to.join(folder)).is_empty());
    }
    deaths == 0
}

/// Without its drive, an original looks just like one that is already gone.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn what_went_away_with_its_drive_is_not_gone() {
    for file_system in DRIVES {
        let disk = Mutex::new(VirtualDisk::create(file_system, 64).expect(WHY));
        let root = disk.lock().unwrap().root().unwrap();
        let folder = Folder::new();
        let names = ["a.txt", "b.txt", "c.txt"].map(OsString::from);
        for name in &names {
            fs::write(root.join(name), "content").unwrap();
        }
        let to = folder.join("to");
        let store = Store::at(folder.join("state"));
        let wanted = Wanted {
            source: &root,
            destination: &to,
            only: Some(names.to_vec()),
            moves: true,
            verify: Verify::Blake3,
            jobs: 1,
        };
        let once = AtomicBool::new(false);
        let pull = DoAt(Step::Left, |_: &Path| {
            if !once.swap(true, Ordering::Relaxed) {
                disk.lock().unwrap().unplug().unwrap();
            }
        });
        let begin = || store.begin(&wanted).unwrap();
        let summary = halfway(begin().run(&Control::new(), &Progress::default(), None, &pull));
        assert_eq!((summary.lost, summary.removed), (Some(Side::Source), 1), "{summary:?}");

        disk.lock().unwrap().plug().unwrap();
        assert_eq!(disk.lock().unwrap().root().unwrap(), root, "the test needs the same letter");
        finished(begin().run(&Control::new(), &Progress::default(), None, &Unattended));
        for name in &names {
            assert!(!root.join(name).exists());
            assert_eq!(fs::read(to.join(name)).unwrap(), b"content");
        }
        assert!(store.unfinished().unwrap().is_empty());
    }
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn stopping_or_losing_a_drive_while_the_originals_go() {
    for file_system in DRIVES {
        let disk = Mutex::new(VirtualDisk::create(file_system, 400).expect(WHY));
        let root = disk.lock().unwrap().root().unwrap();

        let scene = Scene::new(Some(&root));
        let control = Control::new();
        let left = AtomicUsize::new(3);
        let stop = DoAt(Step::Left, |_: &Path| {
            if left.fetch_sub(1, Ordering::Relaxed) == 1 {
                control.postpone();
            }
        });
        let progress = Progress::default();
        let summary = halfway(scene.begin().run(&control, &progress, None, &stop));
        assert!(summary.cancelled && summary.removed == 3, "{summary:?}");
        assert!(progress.look().leaving && progress.look().removed_files == 3);
        scene.assert_nothing_lost();
        let summary = finished(scene.run());
        assert_eq!(summary.removed, FILES - 3, "{summary:?}");
        scene.assert_moved();

        // The one that receives them goes away.
        let scene = Scene::new(Some(&root));
        let left = AtomicUsize::new(3);
        let pull = DoAt(Step::Left, |_: &Path| {
            if left.fetch_sub(1, Ordering::Relaxed) == 1 {
                disk.lock().unwrap().unplug().unwrap();
            }
        });
        let summary = halfway(scene.run_with(None, &pull));
        assert_eq!((summary.lost, summary.removed), (Some(Side::Destination), 3), "{summary:?}");
        assert!(summary.problems.is_empty(), "{summary:?}");
        disk.lock().unwrap().plug().unwrap();
        assert_eq!(disk.lock().unwrap().root().unwrap(), root, "the test needs the same letter");
        scene.assert_nothing_lost();
        let summary = finished(scene.run());
        assert_eq!(summary.removed, FILES - 3, "{summary:?}");
        scene.assert_moved();

        // The one that has the originals.
        let mut scene = Scene::new(Some(&root));
        let home = scene.folder.join("home");
        let there = scene.to.clone();
        fs::create_dir_all(there.parent().unwrap()).unwrap();
        scene.all = plant(&there);
        (scene.from, scene.to) = (there, home);
        let left = AtomicUsize::new(3);
        let pull = DoAt(Step::Left, |_: &Path| {
            if left.fetch_sub(1, Ordering::Relaxed) == 1 {
                disk.lock().unwrap().unplug().unwrap();
            }
        });
        let summary = halfway(scene.run_with(None, &pull));
        assert_eq!((summary.lost, summary.removed), (Some(Side::Source), 3), "{summary:?}");
        disk.lock().unwrap().plug().unwrap();
        scene.assert_nothing_lost();
        let summary = finished(scene.run());
        // The last one may have come back: its drive had not written down that it was gone.
        assert!(summary.removed >= FILES - 3, "{summary:?}");
        assert!(!scene.from.exists());
        assert!(contents(&scene.to) == scene.all);
    }
}

/// The worst of all: the copy and the original are the same file, seen through two paths.
#[test]
#[ignore = "shares folders: FIU_LAB=1, elevated, -- --ignored"]
fn the_same_folder_through_the_network_is_not_deleted() {
    let mut scene = Scene::new(None);
    let share = Share::new(&scene.from).expect(WHY);
    scene.to = share.path();
    for (from, to) in [(scene.from.clone(), share.path()), (share.path(), scene.from.clone())] {
        (scene.from, scene.to) = (from, to);
        // The first time everything already exists. One in use makes it worth coming back, and then
        // what is there may be taken for what an earlier run did.
        let held = hold(&scene.from.join("inner/c.txt"));
        let first = scene.run();
        drop(held);
        scene.assert_nothing_deleted();
        let second = scene.run();
        scene.assert_nothing_deleted();
        println!("{first:?}\n{second:?}");
        for decision in [Decision::Skip, Decision::Replace] {
            scene.run_with(Some(&always(decision)), &Unattended);
            scene.assert_nothing_lost();
        }
        for unfinished in scene.store().unfinished().unwrap() {
            scene.store().forget(unfinished.id).unwrap();
        }
    }
    // If the paths did not give it away, as may happen with other servers, this would: a copy that is
    // held cannot be opened again to delete it.
    let [here, there] = [scene.from.join("a.txt"), scene.to.join("a.txt")];
    for (copy, original) in [(&here, &there), (&there, &here)] {
        let open = |path: &Path, share| {
            const DELETE: u32 = 0x1_0000;
            File::options().access_mode(DELETE).share_mode(share).open(path)
        };
        let held = open(copy, 0x3).unwrap();
        let error = open(original, 0x1).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(32), "{error}");
        drop(held);
        open(original, 0x1).unwrap();
    }
    // Through a real one, to another folder.
    let mut scene = Scene::new(None);
    let there = scene.folder.join("there");
    fs::create_dir(&there).unwrap();
    let share = Share::new(&there).expect(WHY);
    scene.to = share.path().join("to");
    let summary = finished(scene.run());
    assert_eq!(summary.removed, FILES, "{summary:?}");
    assert!(!scene.from.exists());
    assert!(contents(&there.join("to")) == scene.all);
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn the_second_check_says_how_far_it_is() {
    let disk = VirtualDisk::create(FileSystem::Ntfs, 400).expect(WHY);
    let scene = Scene::new(Some(&disk.root().unwrap()));
    let progress = Progress::default();
    // How much was done before each original, and with how many gone.
    let seen = Mutex::new(Vec::new());
    let look = DoAt(Step::Leaving, |_: &Path| {
        let now = progress.look();
        assert!(now.leaving && now.active.is_empty(), "{now:?}");
        assert_eq!(now.compared_bytes, now.found_bytes, "it adds nothing to the copy");
        seen.lock().unwrap().push((now.checked_again_bytes, now.removed_files));
    });
    let summary = finished(scene.begin().run(&Control::new(), &progress, None, &look));
    assert_eq!(summary.removed, FILES);
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen[0], (0, 0));
    assert!(seen.is_sorted() && seen.len() == FILES as usize, "{seen:?}");
    let last = progress.look();
    assert_eq!(last.checked_again_bytes, last.found_bytes);
    assert!(last.active.is_empty());
    scene.assert_moved();
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_matching_size_and_date_do_not_authorize_deletion() {
    let disk = VirtualDisk::create(FileSystem::Ntfs, 400).expect(WHY);
    let root = disk.root().unwrap();
    for extra in [false, true] {
        let mut scene = Scene::new(Some(&root));
        scene.only = Some(vec!["b.txt".into()]);
        let from = scene.from.join("b.txt");
        let to = scene.to.join("b.txt");
        let notes = "b.txt:notes";
        if extra {
            fs::write(scene.from.join(notes), "first").unwrap();
        }
        let change = DoAt(Step::Leaving, |_: &Path| {
            let written = fs::metadata(&to).unwrap().modified().unwrap();
            if extra {
                fs::write(scene.to.join(notes), "other").unwrap();
            } else {
                let mut data = fs::read(&to).unwrap();
                data[0] ^= 1;
                fs::write(&to, data).unwrap();
            }
            File::options().write(true).open(&to).unwrap().set_modified(written).unwrap();
        });
        let summary = halfway(scene.run_with(None, &change));
        assert_eq!(summary.removed, 0, "{summary:?}");
        assert!(matches!(summary.problems[0].trouble, Trouble::Stays(Stay::Changed)));
        assert_eq!(fs::read(&from).unwrap(), sample(7000));
        if extra {
            assert_eq!(fs::read(scene.from.join(notes)).unwrap(), b"first");
            let again = finished(scene.run());
            assert_eq!((again.conflicts, again.removed), (1, 0), "{again:?}");
            assert!(from.exists());
        }
    }
}
