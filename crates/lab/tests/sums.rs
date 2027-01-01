//! Lists of sums in disks that fail, go away or are full.
#![cfg(windows)]

use fiu_core::control::Control;
use fiu_core::copy::audit::{Checked, Wrong, check, make};
use fiu_core::copy::{Progress, Request, is_damaged};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::failing::{FailingDisk, Fault, timed};
use fiu_lab::folder::{Folder, sample, temporaries};
use std::path::Path;
use std::time::Duration;
use std::{fs, thread};

const FILES: u8 = 4;
/// Beyond the size where one thread reads and another one adds.
const SIZE: usize = 20_000_000;

fn list_of(folder: &Path, list: &Path) {
    let (control, progress) = (Control::new(), Progress::default());
    let made = make(&Request::new(folder, list, &control, &progress)).unwrap();
    assert!(made.findings.is_fine() && made.list.is_some(), "{made:?}");
}

/// Different files, each one with its name.
fn plant(from: &Path) -> Vec<Vec<u8>> {
    fs::create_dir(from).unwrap();
    let sample = sample(SIZE);
    let contents: Vec<Vec<u8>> =
        (0..FILES).map(|n| sample.iter().map(|byte| byte ^ (n * 17)).collect()).collect();
    for (n, content) in contents.iter().enumerate() {
        fs::write(from.join(format!("{n}.bin")), content).unwrap();
    }
    contents
}

fn checked(from: &Path, list: &Path, control: &Control) -> Checked {
    let progress = Progress::default();
    let (checked, took) = timed(|| check(&Request::new(from, list, control, &progress)).unwrap());
    println!("{took:?}: {:?}", checked.findings);
    checked
}

/// Windows has the whole file in memory, and it is fine there. In the disk it is not.
#[test]
#[ignore = "needs administrator permission"]
fn what_is_read_is_the_disk_and_not_the_memory() {
    for file_system in ["ntfs", "exfat"] {
        let disk = FailingDisk::create(file_system, 200).unwrap();
        let (from, folder) = (disk.root().join("from"), Folder::new());
        let contents = plant(&from);
        let list = folder.join("list.sha256");
        list_of(&from, &list);
        for n in 0..FILES {
            assert!(fs::read(from.join(format!("{n}.bin"))).unwrap() == contents[usize::from(n)]);
        }
        let bad = &contents[2][9 << 20..][..4096];
        assert_eq!(disk.fail_at(bad, Fault::Unreadable(Duration::ZERO)), 4096);
        assert!(fs::read(from.join("2.bin")).unwrap() == contents[2], "it was not in memory");

        let found = checked(&from, &list, &Control::new()).findings;
        assert_eq!((found.good, found.unknown, found.changed, found.missing), (3, 1, 0, 0));
        let (path, Wrong::Unread(error)) = &found.problems[0] else { panic!("{found:?}") };
        assert!(path == Path::new("2.bin") && is_damaged(error), "{found:?}");
        assert!(found.is_finished());
        disk.heal();
        assert!(checked(&from, &list, &Control::new()).is_fine());
    }
}

/// None of its files is called different or missing because of that.
#[test]
#[ignore = "needs administrator permission"]
fn a_disk_that_goes_away_is_told_as_such() {
    let mut disk = VirtualDisk::create(FileSystem::Ntfs, 200).unwrap();
    let (from, folder) = (disk.root().unwrap().join("from"), Folder::new());
    plant(&from);
    let list = folder.join("list.sha256");
    list_of(&from, &list);
    let (control, progress) = (Control::new(), Progress::default());
    let found = thread::scope(|scope| {
        let request = Request::new(&from, &list, &control, &progress);
        let checking = scope.spawn(move || check(&request).unwrap().findings);
        while progress.look().compared_bytes == 0 && !checking.is_finished() {
            thread::sleep(Duration::from_millis(1));
        }
        control.pause();
        disk.unplug().unwrap();
        control.go_on();
        checking.join().unwrap()
    });
    println!("{found:?}");
    assert!(found.lost && !found.cancelled, "{found:?}");
    assert_eq!((found.changed, found.missing, found.unknown), (0, 0, 0));
}

#[test]
#[ignore = "needs administrator permission"]
fn a_disk_that_never_answers_does_not_hold_it() {
    let disk = FailingDisk::create("ntfs", 200).unwrap();
    let (from, folder) = (disk.root().join("from"), Folder::new());
    plant(&from);
    let list = folder.join("list.sha256");
    list_of(&from, &list);
    disk.forget_what_was_read().unwrap();
    // From the first look at the folder on.
    disk.fail_everywhere(Fault::Silent);
    let control = Control::with_patience(Duration::from_millis(500));
    let progress = Progress::default();
    let (result, took) = timed(|| check(&Request::new(&from, &list, &control, &progress)));
    println!("{took:?}: {result:?}");
    if let Ok(checked) = result {
        let found = checked.findings;
        assert!(!found.is_fine() && found.changed + found.missing == 0, "{found:?}");
    }
    assert!(took < Duration::from_secs(40), "{took:?}");
    disk.heal();
}

#[test]
#[ignore = "needs administrator permission"]
fn a_list_that_does_not_fit_leaves_nothing() {
    let disk = VirtualDisk::create(FileSystem::Ntfs, 64).unwrap();
    let (root, folder) = (disk.root().unwrap(), Folder::new());
    let from = folder.join("from");
    fs::create_dir(&from).unwrap();
    for n in 0..200 {
        fs::write(from.join(format!("{n}.bin")), [n]).unwrap();
    }
    disk.fill("full").unwrap();
    let (control, progress) = (Control::new(), Progress::default());
    let list = root.join("list.sha256");
    let result = make(&Request::new(&from, &list, &control, &progress));
    assert!(result.is_err(), "{result:?}");
    assert!(!list.exists() && temporaries(&root).is_empty());
}
