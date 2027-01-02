//! Lists of sums that are made while copying. What they say is compared with what a separate reading of
//! the originals says.
#![cfg(windows)]

use fiu_core::checkpoint::{Checkpoint, Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::audit::{check, make};
use fiu_core::copy::{
    Clash, Decision, Judge, Naming, Progress, Request, Side, Snapshot, Stage, Summary, Trouble,
    Verify,
};
use fiu_core::operation::{Operation, Ran, Store, Wanted};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::faults::DoAt;
use fiu_lab::folder::{Folder, contents, sample, temporaries};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

/// Each one is read in a different way: whole, by Windows, and by Fiu with a thread to write.
const SIZES: [usize; 10] = [
    0,
    1,
    5000,
    1 << 20,
    (1 << 20) + 1,
    9_000_000,
    (16 << 20) - 1,
    16 << 20,
    (16 << 20) + 4097,
    30_000_001,
];

struct Scene {
    folder: Folder,
    from: PathBuf,
    to: PathBuf,
    moves: bool,
}

impl Scene {
    fn new() -> Self {
        let folder = Folder::new();
        let (from, to) = (folder.join("from"), folder.join("to"));
        fs::create_dir_all(from.join("inner/deeper")).unwrap();
        for (n, size) in SIZES.into_iter().enumerate() {
            let place = ["", "inner", "inner/deeper"][n % 3];
            fs::write(from.join(place).join(format!("{size}.bin")), sample(size)).unwrap();
        }
        // With a note of their own, they go another way.
        for size in [5000, 9_000_000, 16 << 20] {
            let path = from.join(format!("noted {size}.bin"));
            fs::write(&path, sample(size)).unwrap();
            fs::write(from.join(format!("noted {size}.bin:note")), "from the internet").unwrap();
        }
        Self { folder, from, to, moves: false }
    }

    fn begin(&self, sums: bool) -> Operation {
        let wanted = Wanted {
            source: &self.from,
            destination: &self.to,
            only: None,
            moves: self.moves,
            verify: Verify::Blake3,
            jobs: 3,
        };
        let store = Store::at(self.folder.join("state"));
        let mut operation = store.begin(&wanted).unwrap();
        operation.lists(sums);
        operation
    }

    /// The lines of a list of the originals, read on their own.
    fn lines(&self) -> BTreeSet<String> {
        let list = self.folder.join("apart.sha256");
        let (control, progress) = (Control::new(), Progress::default());
        make(&Request::new(&self.from, &list, &control, &progress)).unwrap();
        let lines = lines(&list);
        fs::remove_file(list).unwrap();
        lines
    }

    /// The list is there, it says the same as the originals, and the copy is as it says.
    #[track_caller]
    fn assert_listed(&self, summary: &Summary, expected: &BTreeSet<String>) {
        let list = summary.list.as_ref().unwrap_or_else(|| panic!("{summary:?}"));
        assert!(list.parent().unwrap().ends_with("to"), "{list:?}");
        assert!(lines(list) == *expected, "{:#?}\n{expected:#?}", lines(list));
        let (control, progress) = (Control::new(), Progress::default());
        let checked = check(&Request::new(&self.to, list, &control, &progress)).unwrap();
        assert!(checked.is_fine() && checked.extras == 0, "{checked:?}");
        assert!(temporaries(&self.to).is_empty());
    }
}

fn lines(list: &Path) -> BTreeSet<String> {
    fs::read_to_string(list).unwrap().lines().map(str::to_owned).collect()
}

fn run(operation: Operation, control: &Control, checkpoint: &dyn Checkpoint) -> (Ran, Snapshot) {
    let progress = Progress::default();
    let ran = operation.run(control, &progress, None, checkpoint);
    (ran, progress.look())
}

fn finish(operation: Operation) -> (Summary, Snapshot) {
    let (ran, seen) = run(operation, &Control::new(), &Unattended);
    let Ran::Finished(summary) = ran else { panic!("{ran:?}") };
    (summary, seen)
}

/// Stops once so many files have arrived.
fn stop_after(operation: Operation, files: usize) -> Summary {
    let (control, left) = (Control::new(), AtomicUsize::new(files));
    let press = DoAt(Step::Published, |_: &Path| {
        if left.fetch_sub(1, Ordering::Relaxed) == 1 {
            control.cancel();
        }
    });
    let (Ran::Halfway(summary, None), _) = run(operation, &control, &press) else { panic!() };
    assert!(summary.cancelled && summary.list.is_none());
    summary
}

/// Only looks at the names: somebody may be using a file.
fn has_list(folder: &Path) -> bool {
    fs::read_dir(folder).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        path.extension().is_some_and(|it| it == "sha256")
    })
}

#[test]
fn it_says_what_was_read_while_copying() {
    let scene = Scene::new();
    let (expected, all) = (scene.lines(), contents(&scene.from));
    let date = fs::metadata(&scene.from).unwrap().modified().unwrap();
    let (summary, seen) = finish(scene.begin(true));
    assert!(summary.is_complete(), "{summary:?}");
    assert_eq!(seen.listed_bytes, 0, "nothing had to be read again");
    assert!(!seen.listing);
    scene.assert_listed(&summary, &expected);
    assert!(summary.list.as_ref().unwrap().ends_with("to.sha256"), "{summary:?}");
    assert_eq!(fs::metadata(&scene.to).unwrap().modified().unwrap(), date, "the folder's date");
    fs::remove_file(summary.list.unwrap()).unwrap();
    assert!(contents(&scene.to) == all);
}

#[test]
fn nobody_gets_a_list_without_asking() {
    let scene = Scene::new();
    let (summary, _) = finish(scene.begin(false));
    assert!(summary.list.is_none() && !has_list(&scene.to));
}

#[test]
fn it_covers_every_run() {
    for files in [1, 4, 9] {
        let scene = Scene::new();
        let expected = scene.lines();
        stop_after(scene.begin(true), files);
        assert!(!has_list(&scene.to), "a list that is not whole would look like one that is");
        let (summary, seen) = finish(scene.begin(true));
        assert!(summary.confirmed >= files as u64, "{summary:?}");
        assert_eq!(seen.listed_bytes, 0, "the sums of the other run were written down");
        scene.assert_listed(&summary, &expected);
    }
}

#[test]
fn what_has_no_sum_is_read_at_the_end() {
    let scene = Scene::new();
    let expected = scene.lines();
    stop_after(scene.begin(false), 9);
    let (summary, seen) = finish(scene.begin(true));
    assert!(seen.listed_bytes > 0);
    scene.assert_listed(&summary, &expected);
}

#[test]
fn a_big_file_that_stopped_in_the_middle_has_the_sum_of_all_of_it() {
    let scene = Scene::new();
    fs::write(scene.from.join("huge.bin"), sample(150_000_000)).unwrap();
    let expected = scene.lines();
    let (control, progress) = (Control::new(), Progress::default());
    let ran = thread::scope(|scope| {
        let operation = scene.begin(true);
        let copying = scope.spawn(|| operation.run(&control, &progress, None, &Unattended));
        let is_halfway = |now: &Snapshot| {
            now.active.iter().any(|it| it.path.ends_with("huge.bin") && it.copied > 20_000_000)
        };
        while !is_halfway(&progress.look()) && !copying.is_finished() {
            thread::sleep(Duration::from_millis(1));
        }
        control.postpone();
        copying.join().unwrap()
    });
    assert!(matches!(ran, Ran::Halfway(..)), "{ran:?}");
    let (summary, seen) = finish(scene.begin(true));
    println!("{} bytes were kept", seen.kept_bytes);
    assert!(seen.kept_bytes > 0);
    scene.assert_listed(&summary, &expected);
}

#[test]
fn it_waits_until_nothing_is_missing() {
    let scene = Scene::new();
    let expected = scene.lines();
    let in_use = File::options().read(true).share_mode(0).open(scene.from.join("0.bin")).unwrap();
    let (ran, _) = run(scene.begin(true), &Control::new(), &Unattended);
    let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
    assert!(summary.errors == 1 && summary.list.is_none() && !has_list(&scene.to), "{summary:?}");
    drop(in_use);
    let (summary, _) = finish(scene.begin(true));
    scene.assert_listed(&summary, &expected);
}

/// What was there is not in the list, and what arrives is there with the name that it got.
#[test]
fn names_that_were_taken() {
    struct Both;
    impl Judge for Both {
        fn decide(&self, _: &Clash) -> Option<Decision> {
            Some(Decision::KeepBoth(Naming::default()))
        }
    }
    let scene = Scene::new();
    fs::write(scene.from.join("to.sha256"), "a file like any other").unwrap();
    let mut expected = scene.lines();
    fs::create_dir(&scene.to).unwrap();
    fs::write(scene.to.join("0.bin"), "it was here before").unwrap();
    let line = expected.iter().find(|line| line.ends_with("*0.bin")).unwrap().clone();
    expected.remove(&line);
    expected.insert(line.replace("0.bin", "0 (2).bin"));

    let progress = Progress::default();
    let ran = scene.begin(true).run(&Control::new(), &progress, Some(&Both), &Unattended);
    let Ran::Finished(summary) = ran else { panic!("{ran:?}") };
    let list = summary.list.as_ref().unwrap();
    assert!(list.ends_with("to (2).sha256"), "{list:?}");
    assert!(lines(list) == expected, "{:#?}", lines(list));
    assert_eq!(fs::read(scene.to.join("0.bin")).unwrap(), b"it was here before");
}

#[test]
fn one_file_has_its_list_next_to_it() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from.iso"), folder.join("new/to.iso"));
    fs::write(&from, sample(3_000_000)).unwrap();
    let wanted = Wanted {
        source: &from,
        destination: &to,
        only: None,
        moves: false,
        verify: Verify::Blake3,
        jobs: 1,
    };
    let mut operation = Store::at(folder.join("state")).begin(&wanted).unwrap();
    operation.lists(true);
    let (summary, _) = finish(operation);
    let list = summary.list.unwrap();
    assert!(list.ends_with("new/to.iso.sha256"), "{list:?}");
    assert!(fs::read_to_string(&list).unwrap().ends_with(" *to.iso\n"));
    let (control, progress) = (Control::new(), Progress::default());
    let checked = check(&Request::new(list.parent().unwrap(), &list, &control, &progress));
    assert!(checked.unwrap().is_fine());
}

/// If the list cannot be made, the originals stay.
#[test]
#[ignore = "needs administrator permission"]
fn no_original_goes_away_before_the_list() {
    let disk = VirtualDisk::create(FileSystem::Ntfs, 300).unwrap();
    let mut scene = Scene::new();
    (scene.to, scene.moves) = (disk.root().unwrap().join("to"), true);
    let (expected, all) = (scene.lines(), contents(&scene.from));
    // Nobody noted down the sums of these.
    stop_after(scene.begin(false), 5);
    let arrived = contents(&scene.to).into_iter().find(|(_, content)| content.is_some()).unwrap().0;
    let in_use = File::options().read(true).share_mode(0).open(scene.to.join(arrived)).unwrap();
    let (ran, _) = run(scene.begin(true), &Control::new(), &Unattended);
    let Ran::Halfway(summary, None) = ran else { panic!("{ran:?}") };
    assert!(summary.list.is_none() && summary.removed == 0 && !has_list(&scene.to));
    let is_about_the_list =
        |trouble: &Trouble| matches!(trouble, Trouble::Failed { stage: Stage::WritingList, .. });
    assert!(is_about_the_list(&summary.problems[0].trouble), "{summary:?}");
    assert!(contents(&scene.from) == all, "every original is still there");
    drop(in_use);

    let (summary, _) = finish(scene.begin(true));
    assert!(!scene.from.exists(), "{summary:?}");
    scene.assert_listed(&summary, &expected);
}

/// What was just copied to it is in doubt, so it cannot be taken for a failure of the list.
#[test]
#[ignore = "needs administrator permission"]
fn a_drive_that_goes_away_during_the_list_is_lost() {
    let mut disk = VirtualDisk::create(FileSystem::Ntfs, 300).unwrap();
    let mut scene = Scene::new();
    scene.to = disk.root().unwrap().join("to");
    let expected = scene.lines();
    stop_after(scene.begin(false), expected.len() - 1);
    let (control, progress) = (Control::new(), Progress::default());
    let ran = thread::scope(|scope| {
        let operation = scene.begin(true);
        let copying = scope.spawn(|| operation.run(&control, &progress, None, &Unattended));
        while progress.look().listed_bytes == 0 && !copying.is_finished() {
            thread::sleep(Duration::from_millis(1));
        }
        control.pause();
        disk.unplug().unwrap();
        control.go_on();
        copying.join().unwrap()
    });
    let Ran::Halfway(summary, _) = ran else { panic!("{ran:?}") };
    assert_eq!(summary.lost, Some(Side::Destination), "{summary:?}");
    assert!(summary.list.is_none() && summary.errors == 0, "{summary:?}");

    disk.plug().unwrap();
    scene.to = disk.root().unwrap().join("to");
    let (summary, _) = finish(scene.begin(true));
    scene.assert_listed(&summary, &expected);
}

#[test]
fn the_list_has_the_name_of_what_was_chosen() {
    let scene = Scene::new();
    let list_of = |only: &[&str], to: &str| {
        let to = scene.folder.join(to);
        let wanted = Wanted {
            source: &scene.from,
            destination: &to,
            only: Some(only.iter().map(Into::into).collect()),
            moves: false,
            verify: Verify::Blake3,
            jobs: 1,
        };
        let mut operation = Store::at(scene.folder.join("state")).begin(&wanted).unwrap();
        operation.lists(true);
        let list = finish(operation).0.list.unwrap();
        assert_eq!(list.parent().unwrap().file_name(), to.file_name());
        list.file_name().unwrap().to_str().unwrap().to_owned()
    };
    assert_eq!(list_of(&["inner"], "one"), "inner.sha256");
    assert_eq!(list_of(&["noted 5000.bin"], "two"), "noted 5000.bin.sha256");
    assert_eq!(list_of(&["inner", "noted 5000.bin"], "three"), "three.sha256");
}
