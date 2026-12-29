//! The copy of one file against disks that fill up or go away.
#![cfg(windows)]

use fiu_core::checkpoint::{Checkpoint, Step, Unattended};
use fiu_core::copy::{Outcome, Rejection, Verify};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::faults::{DoAt, FailAt};
use fiu_lab::folder::{Folder, copy, sample, temporaries};
use std::fs;
use std::io::{self, ErrorKind};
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

/// Writes down how much had been read from a disk at every step.
struct Meter<'a> {
    disk: &'a VirtualDisk,
    readings: Mutex<Vec<(Step, u64)>>,
}

impl Checkpoint for Meter<'_> {
    fn reached(&self, step: Step, _: &Path) -> io::Result<()> {
        self.readings.lock().unwrap().push((step, self.disk.bytes_read()?));
        Ok(())
    }
}

/// Windows does not let anybody alter the image of a plugged disk behind its back, so this looks at
/// it from the other side: every byte of the copy has to come out of the drive.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn the_copy_is_read_from_the_drive_and_the_source_only_once() {
    const SIZE: u64 = 20 << 20;
    let read_during = |disk: &VirtualDisk, work: &dyn Fn()| {
        let before = disk.bytes_read().unwrap();
        work();
        disk.bytes_read().unwrap() - before
    };
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let mut from = VirtualDisk::create(file_system, 64).expect(WHY);
        let to = VirtualDisk::create(file_system, 64).expect(WHY);
        fs::write(from.root().unwrap().join("from"), sample(SIZE as usize)).unwrap();
        // So that nothing of it stays in memory.
        from.unplug().unwrap();
        from.plug().unwrap();
        let (source, destination) = (from.root().unwrap().join("from"), to.root().unwrap());

        let meter = Meter { disk: &to, readings: Mutex::default() };
        let from_source = read_during(&from, &|| {
            let report = copy(&source, &destination.join("to"), Verify::Blake3, &meter);
            assert!(
                matches!(report.outcome, Outcome::Published { compared: true, .. }),
                "{report:?}"
            );
        });
        let readings = meter.readings.into_inner().unwrap();
        let at = |wanted| readings.iter().find(|(step, _)| *step == wanted).unwrap().1;
        let compared = at(Step::Verified) - at(Step::Copied);

        // The ordinary way, to be sure that the counter tells one from the other.
        let ordinary = destination.join("ordinary");
        fs::write(&ordinary, sample(SIZE as usize)).unwrap();
        let from_memory = read_during(&to, &|| drop(fs::read(&ordinary).unwrap()));

        println!(
            "{file_system:?}: {compared} read from the copy's drive while comparing, {from_source} \
             from the source's, {from_memory} when reading the ordinary way"
        );
        assert!(compared >= SIZE);
        assert!((SIZE..SIZE + SIZE / 4).contains(&from_source));
        assert!(from_memory < SIZE / 4);
    }
}

/// Windows refuses to send a read-only file to the drive, and exFAT has rules of its own.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_read_only_file_arrives_read_only() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let disk = VirtualDisk::create(file_system, 64).expect(WHY);
        let root = disk.root().unwrap();
        let folder = Folder::new();
        let from = folder.join("from");
        fs::write(&from, "content").unwrap();
        let set = |path: &Path, read_only| {
            let mut permissions = fs::metadata(path).unwrap().permissions();
            permissions.set_readonly(read_only);
            fs::set_permissions(path, permissions).unwrap();
        };
        set(&from, true);
        for (name, verify) in [("compared", Verify::Blake3), ("not", Verify::None)] {
            let report = copy(&from, &root.join(name), verify, &Unattended);
            assert!(matches!(report.outcome, Outcome::Published { .. }), "{report:?}");
            assert!(fs::metadata(root.join(name)).unwrap().permissions().readonly());
            assert_eq!(fs::read_to_string(root.join(name)).unwrap(), "content");
        }
        // And if it goes wrong, being read-only does not save the temporary.
        let fail = FailAt { step: Step::Verified, os_error: 5 };
        let report = copy(&from, &root.join("failed"), Verify::Blake3, &fail);
        assert!(report.leftover.is_none(), "{report:?}");
        assert!(temporaries(&root).is_empty());
        set(&from, false);
    }
}

/// Windows leaves behind what exFAT cannot keep, and says nothing. We do.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn what_a_drive_cannot_keep_is_told_about() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let disk = VirtualDisk::create(file_system, 64).expect(WHY);
        let folder = Folder::new();
        let streams = [("plain", None), ("web", Some("Zone.Identifier")), ("more", Some("notes"))];
        // The first size goes through our own way of copying, and the other one through Windows'.
        for size in [9, 5 << 20] {
            for (name, stream) in streams {
                let from = folder.join(&format!("{name}-{size}"));
                fs::write(&from, sample(size)).unwrap();
                if let Some(stream) = stream {
                    fs::write(format!("{}:{stream}", from.display()), "something").unwrap();
                }
                for verify in [Verify::Blake3, Verify::None] {
                    let to = disk.root().unwrap().join(format!("{name}-{size}-{verify:?}"));
                    let report = copy(&from, &to, verify, &Unattended);
                    let Outcome::Published { stripped, .. } = report.outcome else {
                        panic!("{report:?}")
                    };
                    let expected = file_system == FileSystem::ExFat && name == "more";
                    assert_eq!(stripped, expected, "{file_system:?}, {name}, {size}, {verify:?}");
                    assert!(fs::read(&to).unwrap() == sample(size));
                }
            }
        }
    }
}
