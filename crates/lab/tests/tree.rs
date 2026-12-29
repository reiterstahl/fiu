//! Folders: that everything arrives, and that nothing outside gets touched.
#![cfg(windows)]

use fiu_core::checkpoint::{Step, Unattended};
use fiu_core::copy::{
    MAX_PROBLEMS, Progress, QUEUE, Rejection, Request, Stage, Summary, Trouble, Verify, copy,
};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::faults::{DoAt, pause_at};
use fiu_lab::folder::{Folder, contents, copy_tree, sample, temporaries};
use std::fs::{self, File, FileTimes};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES};

/// A link between folders that, unlike the other kind, anybody can create.
fn junction(link: &Path, target: &Path) {
    // `mklink` takes a forward slash for an option.
    let paths = [link, target].map(|path| path.to_str().unwrap().replace('/', "\\"));
    let status = Command::new("cmd").args(["/c", "mklink", "/J"]).args(paths).output().unwrap();
    assert!(status.status.success(), "{status:?}");
}

/// Files of several sizes in folders of several depths, some of them empty.
fn plant(root: &Path) {
    let long = ["a long folder name that repeats itself"; 9].join("/");
    for name in ["", "empty", "empty/inside", "ñandú 夏 🦥/dos  espacios", &long] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    for number in 0..40 {
        fs::write(root.join(format!("{number}.bin")), sample(number * 37)).unwrap();
    }
    fs::write(root.join("ñandú 夏 🦥/dos  espacios/é.txt"), "é").unwrap();
    fs::write(root.join(&long).join("deep.bin"), sample(3 << 20)).unwrap();
}

#[track_caller]
fn assert_complete(summary: &Summary) {
    assert!(summary.is_complete() && summary.problems.is_empty(), "{summary:?}");
}

#[track_caller]
fn only_problem(summary: &Summary) -> &Trouble {
    assert_eq!(summary.problems.len(), 1, "{summary:?}");
    &summary.problems[0].trouble
}

#[test]
fn everything_arrives() {
    let folder = Folder::new();
    let from = folder.join("from");
    plant(&from);
    let expected = contents(&from);
    for jobs in [1, 4, 32] {
        let to = folder.join(&format!("new/to {jobs}"));
        let summary = copy_tree(&from, &to, jobs, &Unattended);
        assert_complete(&summary);
        assert_eq!((summary.published, summary.compared), (42, 42));
        assert!(contents(&to) == expected);
    }
    assert!(contents(&from) == expected);
}

#[test]
fn the_numbers_add_up() {
    let folder = Folder::new();
    plant(&folder.join("from"));
    let progress = Progress::default();
    let summary = copy(&Request {
        source: &folder.join("from"),
        destination: &folder.join("to"),
        verify: Verify::Blake3,
        jobs: 4,
        cancel: &AtomicBool::new(false),
        progress: &progress,
        journal: None,
        checkpoint: &Unattended,
    });
    assert_complete(&summary);
    let now = progress.look();
    assert!(now.all_found);
    assert_eq!((now.found_files, now.published_files), (42, 42));
    assert_eq!((now.found_bytes, now.published_bytes), (summary.bytes, summary.bytes));
    assert_eq!((now.copied_bytes, now.compared_bytes), (summary.bytes, summary.bytes * 2));
}

#[test]
fn new_folders_get_the_dates_and_attributes() {
    let folder = Folder::new();
    let from = folder.join("from");
    fs::create_dir_all(from.join("inner")).unwrap();
    fs::write(from.join("inner/file"), "content").unwrap();
    assert!(Command::new("attrib").arg("+h").arg(from.join("inner")).status().unwrap().success());
    let day = Duration::from_secs(24 * 3600);
    for path in [from.join("inner"), from.clone()] {
        let times = FileTimes::new()
            .set_created(SystemTime::now() - day * 900)
            .set_modified(SystemTime::now() - day * 400);
        File::options()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap()
            .set_times(times)
            .unwrap();
    }
    assert_complete(&copy_tree(&from, &folder.join("to"), 4, &Unattended));
    for name in ["", "inner"] {
        let before = fs::metadata(from.join(name)).unwrap();
        let after = fs::metadata(folder.join("to").join(name)).unwrap();
        assert_eq!(before.last_write_time(), after.last_write_time(), "{name:?}");
        assert_eq!(before.creation_time(), after.creation_time(), "{name:?}");
        assert_eq!(before.file_attributes(), after.file_attributes(), "{name:?}");
    }
}

#[test]
fn a_folder_that_was_there_only_gains_what_was_missing() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    plant(&from);
    fs::create_dir_all(to.join("empty")).unwrap();
    fs::write(to.join("7.bin"), "sentinel").unwrap();
    fs::write(to.join("theirs"), "theirs").unwrap();
    let summary = copy_tree(&from, &to, 4, &Unattended);
    assert_eq!((summary.published, summary.conflicts, summary.errors), (41, 1, 0));
    assert!(matches!(only_problem(&summary), Trouble::Exists));

    let mut expected = contents(&from);
    expected.insert("7.bin".into(), Some(b"sentinel".into()));
    expected.insert("theirs".into(), Some(b"theirs".into()));
    assert!(contents(&to) == expected);
}

#[test]
fn a_file_and_a_folder_with_the_same_name_are_reported() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    fs::create_dir_all(from.join("a")).unwrap();
    fs::write(from.join("a/inside"), "inside").unwrap();
    fs::write(from.join("b"), "file").unwrap();
    fs::create_dir_all(to.join("b")).unwrap();
    fs::write(to.join("a"), "sentinel").unwrap();
    let summary = copy_tree(&from, &to, 1, &Unattended);
    assert_eq!((summary.published, summary.conflicts, summary.errors), (0, 2, 0), "{summary:?}");
    assert_eq!(fs::read_to_string(to.join("a")).unwrap(), "sentinel");
    assert!(to.join("b").is_dir());
}

#[test]
fn one_folder_inside_the_other_is_rejected() {
    let folder = Folder::new();
    let from = folder.join("from");
    fs::create_dir_all(from.join("inner")).unwrap();
    fs::write(from.join("inner/file"), "content").unwrap();
    let alias = folder.join("alias");
    junction(&alias, &from);
    let before = contents(&from);
    let cases = [
        (from.clone(), from.clone()),
        (from.clone(), folder.join("FROM")),
        (from.clone(), from.join("inner")),
        (from.clone(), from.join("new/deeper")),
        (from.clone(), alias.clone()),
        (from.clone(), alias.join("inner/new")),
        (from.join("inner"), from.clone()),
        (from.join("inner"), alias.clone()),
    ];
    for (source, destination) in cases {
        let summary = copy_tree(&source, &destination, 4, &Unattended);
        let Some((_, reason)) = summary.rejected else {
            panic!("{source:?} -> {destination:?}: {summary:?}")
        };
        assert_eq!(reason, Rejection::Overlap, "{source:?} -> {destination:?}");
        assert_eq!(contents(&from), before);
    }
    // Names that only look alike are fine.
    assert_complete(&copy_tree(&from, &folder.join("from 2"), 1, &Unattended));
}

#[test]
fn links_are_reported_and_never_followed() {
    let folder = Folder::new();
    let (from, to, outside) = (folder.join("from"), folder.join("to"), folder.join("outside"));
    fs::create_dir_all(from.join("inner")).unwrap();
    fs::create_dir_all(from.join("target")).unwrap();
    fs::create_dir_all(&to).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(from.join("inner/file"), "content").unwrap();
    fs::write(from.join("target/file"), "content").unwrap();
    // One goes in circles, and another would take files out of the destination.
    junction(&from.join("inner/loop"), &from);
    junction(&to.join("target"), &outside);
    let summary = copy_tree(&from, &to, 4, &Unattended);
    assert_eq!((summary.published, summary.conflicts, summary.errors), (1, 1, 1), "{summary:?}");
    assert!(!to.join("inner/loop").exists());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "it wrote outside the destination");
}

#[test]
fn folders_stay_in_place_while_their_files_are_copied() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    fs::create_dir_all(from.join("inner")).unwrap();
    fs::write(from.join("inner/file"), "content").unwrap();
    let moved = folder.join("moved");
    let meddle = DoAt(Step::Copied, |_: &Path| {
        for path in [&from, &to, &from.join("inner"), &to.join("inner")] {
            assert!(fs::rename(path, &moved).is_err(), "{} could be moved", path.display());
        }
    });
    assert_complete(&copy_tree(&from, &to, 1, &meddle));
}

/// The walker is stuck because the queue is full, and the only worker is busy.
#[test]
fn cancelling_with_a_full_queue_does_not_hang() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    fs::create_dir(&from).unwrap();
    for number in 0..QUEUE * 2 {
        fs::write(from.join(number.to_string()), "content").unwrap();
    }
    let (checkpoint, held) = pause_at(Step::Copied);
    let (cancel, progress) = (AtomicBool::new(false), Progress::default());
    let summary = thread::scope(|scope| {
        let engine = scope.spawn(|| {
            copy(&Request {
                source: &from,
                destination: &to,
                verify: Verify::Blake3,
                jobs: 1,
                cancel: &cancel,
                progress: &progress,
                journal: None,
                checkpoint: &checkpoint,
            })
        });
        held.wait(Duration::from_secs(30)).unwrap();
        // One with the worker, a full queue, and one waiting for room.
        let start = Instant::now();
        while progress.look().found_files < QUEUE as u64 + 2 {
            assert!(start.elapsed() < Duration::from_secs(30), "the queue never filled");
            thread::sleep(Duration::from_millis(5));
        }
        cancel.store(true, Ordering::Relaxed);
        held.resume();
        engine.join().unwrap()
    });
    assert!(summary.cancelled);
    assert_eq!((summary.published, summary.errors), (0, 0), "{summary:?}");
    assert!(contents(&to).is_empty());
}

#[test]
fn a_busy_file_does_not_stop_the_others() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    plant(&from);
    let busy = File::options().append(true).open(from.join("7.bin")).unwrap();
    let summary = copy_tree(&from, &to, 4, &Unattended);
    drop(busy);
    assert_eq!((summary.published, summary.conflicts, summary.errors), (41, 0, 1));
    let Trouble::Failed { stage: Stage::OpeningSource, error } = only_problem(&summary) else {
        panic!("{summary:?}")
    };
    assert_eq!(error.raw_os_error(), Some(32));
    assert!(!to.join("7.bin").exists());
}

#[test]
fn thousands_of_problems_are_counted_but_not_kept() {
    let folder = Folder::new();
    let (from, to) = (folder.join("from"), folder.join("to"));
    let files = MAX_PROBLEMS + 100;
    for side in [&from, &to] {
        fs::create_dir(side).unwrap();
        for number in 0..files {
            fs::write(side.join(number.to_string()), "").unwrap();
        }
    }
    let summary = copy_tree(&from, &to, 8, &Unattended);
    assert_eq!(summary.conflicts, files as u64);
    assert_eq!(summary.problems.len(), MAX_PROBLEMS);
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_disk_that_fills_up_only_has_whole_files() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let disk = VirtualDisk::create(file_system, 64).unwrap();
        let folder = Folder::new();
        let from = folder.join("from");
        fs::create_dir(&from).unwrap();
        for number in 0..40 {
            fs::write(from.join(number.to_string()), sample(2 << 20)).unwrap();
        }
        let to = disk.root().unwrap().join("to");
        let summary = copy_tree(&from, &to, 4, &Unattended);
        println!("{file_system:?}: {} arrived, {} did not", summary.published, summary.errors);
        assert_eq!(summary.published + summary.errors, 40);
        assert!(summary.published > 10 && summary.errors > 5);
        assert!(temporaries(&to).is_empty());
        let arrived = contents(&to);
        assert_eq!(arrived.len() as u64, summary.published);
        assert!(arrived.values().all(|content| content.as_ref() == Some(&sample(2 << 20))));
    }
}

/// From one drive to another, root to root, which is how a USB drive gets backed up.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_whole_drive_leaves_out_what_belongs_to_windows() {
    let source = VirtualDisk::create(FileSystem::ExFat, 64).unwrap();
    let destination = VirtualDisk::create(FileSystem::Ntfs, 64).unwrap();
    let (from, to) = (source.root().unwrap(), destination.root().unwrap());
    fs::create_dir_all(from.join("$RECYCLE.BIN")).unwrap();
    fs::write(from.join("$RECYCLE.BIN/deleted"), "deleted").unwrap();
    fs::create_dir(from.join("photos")).unwrap();
    fs::write(from.join("photos/one.jpg"), sample(50_000)).unwrap();
    let summary = copy_tree(&from, &to, 4, &Unattended);
    assert_complete(&summary);
    println!("left out: {:?}", summary.left_out);
    assert!(!summary.left_out.is_empty());
    assert_eq!(summary.published, 1);
    assert_eq!(fs::read(to.join("photos/one.jpg")).unwrap(), sample(50_000));
    assert!(!to.join("$RECYCLE.BIN/deleted").exists());
}
