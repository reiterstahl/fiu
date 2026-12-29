//! The copy of one file against disks that fill up or go away.
#![cfg(windows)]

use fiu_core::checkpoint::{Step, Unattended};
use fiu_core::copy::{Outcome, Rejection, Verify};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::faults::DoAt;
use fiu_lab::folder::{Folder, copy, sample, temporaries};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Mutex;

const WHY: &str = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored";

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_full_disk_leaves_no_partial_file() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let disk = VirtualDisk::create(file_system, 64).expect(WHY);
        let root = disk.root().unwrap();
        let folder = Folder::new();
        fs::write(folder.join("big"), sample(80 << 20)).unwrap();
        fs::write(folder.join("small"), sample(1 << 20)).unwrap();

        let report = copy(&folder.join("big"), &root.join("big"), Verify::Blake3, &Unattended);
        let Outcome::Failed { stage, error, .. } = report.outcome else { panic!("{report:?}") };
        println!("{file_system:?}: while {stage}: {error}");
        assert_eq!(error.kind(), ErrorKind::StorageFull);
        assert!(report.leftover.is_none());
        assert!(!root.join("big").exists());
        assert!(temporaries(&root).is_empty());

        // The space came back, and what fits still arrives.
        let report = copy(&folder.join("small"), &root.join("small"), Verify::Blake3, &Unattended);
        assert!(matches!(report.outcome, Outcome::Published { .. }), "{report:?}");
        assert!(fs::read(root.join("small")).unwrap() == sample(1 << 20));
        let created = |path: &Path| fs::metadata(path).unwrap().created().unwrap();
        let (before, after) = (created(&folder.join("small")), created(&root.join("small")));
        let apart = before.duration_since(after).unwrap_or_else(|e| e.duration());
        println!("{file_system:?}: the created date moved {apart:?}");
        assert!(apart.as_millis() <= 10);
    }
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_disk_that_goes_away_never_gets_half_a_file() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        for step in [Step::Copied, Step::Verified] {
            let disk = VirtualDisk::create(file_system, 64).expect(WHY);
            let to = disk.root().unwrap().join("to");
            let folder = Folder::new();
            fs::write(folder.join("from"), sample(5 << 20)).unwrap();
            let disk = Mutex::new(disk);
            let pull = DoAt(step, |_: &Path| disk.lock().unwrap().unplug().unwrap());

            let report = copy(&folder.join("from"), &to, Verify::Blake3, &pull);
            println!("{file_system:?}, {step:?}: {report:?}");
            assert!(matches!(report.outcome, Outcome::Failed { .. }));
            assert!(report.leftover.is_some(), "nobody was told about the temporary");
            assert!(fs::read(folder.join("from")).unwrap() == sample(5 << 20));

            let mut disk = disk.into_inner().unwrap();
            disk.plug().unwrap();
            assert!(!disk.root().unwrap().join("to").exists());
        }
    }
}

/// Creating links needs an elevated console too.
#[test]
#[ignore = "creates links: elevated, -- --ignored"]
fn links_are_not_followed_as_a_source_nor_replaced_as_a_destination() {
    let folder = Folder::new();
    let (from, link) = (folder.join("from"), folder.join("link"));
    fs::write(&from, "content").unwrap();
    std::os::windows::fs::symlink_file(&from, &link).unwrap();
    let report = copy(&link, &folder.join("to"), Verify::Blake3, &Unattended);
    let Outcome::Rejected { reason, .. } = &report.outcome else { panic!("{report:?}") };
    assert!(matches!(reason, Rejection::SourceIsLink));
    assert!(!folder.join("to").exists());

    // The link leads back to the source.
    let report = copy(&from, &link, Verify::Blake3, &Unattended);
    let Outcome::Rejected { reason, .. } = &report.outcome else { panic!("{report:?}") };
    assert!(matches!(reason, Rejection::SameFile));

    // And one that leads nowhere is still somebody's file.
    let broken = folder.join("broken");
    std::os::windows::fs::symlink_file(folder.join("nowhere"), &broken).unwrap();
    let report = copy(&from, &broken, Verify::Blake3, &Unattended);
    assert!(matches!(report.outcome, Outcome::Conflict { .. }), "{report:?}");
    assert!(!folder.join("nowhere").exists());
    assert!(fs::symlink_metadata(&broken).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&from).unwrap(), "content");
}
