//! What Windows really does. The design leans on these answers, so they are checked, not assumed.
#![cfg(windows)]

use fiu_core::checkpoint::Unattended;
use fiu_core::copy::{Outcome, Rejection, Verify};
use fiu_core::win32::{
    CopyEvent, Identity, Next, copy_new, delete_after_clearing, delete_read_only, identity,
    rename_new,
};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::folder::{Folder, copy, sample, temporaries};
use std::fs::{self, File, FileTimes};
use std::io::Read;
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime};
use windows_sys::Win32::Foundation::GENERIC_READ;
use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES};

const WHY: &str = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored";

/// Reads and renames through one handle, while nobody else can write or delete.
fn open_guarded(path: &Path) -> File {
    File::options()
        .access_mode(GENERIC_READ | DELETE | FILE_WRITE_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .unwrap()
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn one_handle_can_check_and_publish() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let disk = VirtualDisk::create(file_system, 64).expect(WHY);
        let root = disk.root().unwrap();
        let (temporary, taken, free) = (root.join("t.tmp"), root.join("taken"), root.join("free"));
        fs::write(&temporary, "content").unwrap();
        fs::write(&taken, "sentinel").unwrap();

        let mut file = open_guarded(&temporary);
        let mut content = String::new();
        file.read_to_string(&mut content).unwrap();
        assert_eq!(content, "content");
        assert!(fs::write(&temporary, "changed").is_err(), "{file_system:?}: writable while held");
        assert!(fs::remove_file(&temporary).is_err(), "{file_system:?}: deletable while held");
        assert!(fs::rename(&temporary, root.join("x")).is_err(), "{file_system:?}: renamable");

        let error = rename_new(&file, &taken).unwrap_err();
        println!("{file_system:?}: renaming onto an existing file: {error}");
        assert_eq!(fs::read_to_string(&taken).unwrap(), "sentinel");
        rename_new(&file, &free).unwrap();
        drop(file);
        assert_eq!(fs::read_to_string(&free).unwrap(), "content");
        assert!(!temporary.exists());
    }
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn what_copyfile2_keeps() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let disk = VirtualDisk::create(file_system, 64).expect(WHY);
        let root = disk.root().unwrap();
        let (from, to) = (root.join("from"), root.join("to"));
        fs::write(&from, "content").unwrap();
        let old = SystemTime::now() - Duration::from_secs(400 * 24 * 3600);
        let times = FileTimes::new().set_modified(old).set_created(old);
        File::options().write(true).open(&from).unwrap().set_times(times).unwrap();
        if file_system == FileSystem::Ntfs {
            fs::write(root.join("from:note"), "stream").unwrap();
            // Writing the stream counts as changing the file.
            File::options().write(true).open(&from).unwrap().set_times(times).unwrap();
        }
        let mut permissions = fs::metadata(&from).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&from, permissions).unwrap();

        copy_new(&from, &to, &mut |_| Next::GoOn).unwrap();
        let (before, after) = (fs::metadata(&from).unwrap(), fs::metadata(&to).unwrap());
        println!(
            "{file_system:?}: same modified date: {}; same created date: {}",
            before.last_write_time() == after.last_write_time(),
            before.creation_time() == after.creation_time()
        );
        assert_eq!(before.last_write_time(), after.last_write_time());
        assert!(after.permissions().readonly());
        if file_system == FileSystem::Ntfs {
            assert_eq!(fs::read_to_string(root.join("to:note")).unwrap(), "stream");
        }

        // A read-only temporary must still be possible to clean up.
        let file = open_guarded(&to);
        let deleted = delete_read_only(&file);
        println!("{file_system:?}: deleting a read-only file in one step: {deleted:?}");
        if deleted.is_err() {
            assert_eq!(file_system, FileSystem::ExFat);
            delete_after_clearing(&file).unwrap();
        }
        drop(file);
        assert!(!to.exists());
    }
}

/// What the simpler file systems cannot keep, and how Windows tells about it.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn what_does_not_fit_in_simple_file_systems() {
    let source = VirtualDisk::create(FileSystem::Ntfs, 64).expect(WHY);
    let from = source.root().unwrap();
    fs::write(from.join("note"), "content").unwrap();
    fs::write(from.join("note:stream"), "extra").unwrap();
    let huge = File::create(from.join("huge")).unwrap();
    // It takes no space, only claims it.
    assert!(
        std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(from.join("huge"))
            .status()
            .unwrap()
            .success()
    );
    huge.set_len(5 << 30).unwrap();
    drop(huge);
    for file_system in [FileSystem::ExFat, FileSystem::Fat32] {
        // It only takes from the real disk what gets written.
        let disk = VirtualDisk::create(file_system, 7000).expect(WHY);
        let to = disk.root().unwrap();
        for name in ["note", "huge"] {
            // Enough to know whether it fits, without writing it all.
            let result = copy_new(&from.join(name), &to.join(name), &mut |event| {
                let is_enough = name == "huge" && matches!(event, CopyEvent::Bytes(_));
                if is_enough { Next::Cancel } else { Next::GoOn }
            });
            println!("{file_system:?}, {name}: {result:?}");
        }
        assert_eq!(fs::read_to_string(to.join("note")).unwrap(), "content");
        if file_system == FileSystem::Fat32 {
            let report = copy(&from.join("huge"), &to.join("again"), Verify::Blake3, &Unattended);
            assert!(
                matches!(
                    report.outcome,
                    Outcome::Rejected { reason: Rejection::TooBigForDrive, .. }
                ),
                "{report:?}"
            );
            assert!(temporaries(&to).is_empty());
        }
    }
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn whether_identity_survives() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let mut disk = VirtualDisk::create(file_system, 64).expect(WHY);
        let root = disk.root().unwrap();
        let (short, long) = (root.join("a"), root.join("a much longer name than before.bin"));
        fs::write(&short, "content").unwrap();
        fs::write(root.join("b"), "neighbour").unwrap();
        let first = identity(&File::open(&short).unwrap()).unwrap();
        println!("{file_system:?}: {first:?}");
        assert_eq!(matches!(first, Identity::Long { .. }), file_system == FileSystem::Ntfs);
        fs::rename(&short, &long).unwrap();
        let renamed = identity(&File::open(&long).unwrap()).unwrap();
        disk.unplug().unwrap();
        disk.plug().unwrap();
        let back = disk.root().unwrap().join(long.file_name().unwrap());
        let replugged = identity(&File::open(back).unwrap()).unwrap();
        println!(
            "{file_system:?}: same after renaming: {}; same after unplugging: {}",
            first == renamed,
            renamed == replugged
        );
        if file_system == FileSystem::Ntfs {
            assert_eq!((first, renamed), (renamed, replugged));
        }
    }
}

/// The documentation says that stopping leaves the file there. It does not.
#[test]
fn windows_leaves_what_it_wrote_only_if_we_say_it_is_a_pause() {
    let folder = Folder::new();
    let from = folder.join("from");
    fs::write(&from, sample(20 << 20)).unwrap();
    for (next, stays) in [(Next::Cancel, false), (Next::Stop, true)] {
        let to = folder.join(&format!("{next:?}"));
        let result = copy_new(&from, &to, &mut |event| match event {
            CopyEvent::Bytes(done) if done > 5 << 20 => next,
            _ => Next::GoOn,
        });
        println!("{next:?}: {result:?}");
        assert!(result.is_err());
        assert_eq!(to.exists(), stays);
        if stays {
            // And it writes its own notes over the beginning, to go on later in its own way.
            let (from, to) = (fs::read(&from).unwrap(), fs::read(&to).unwrap());
            let (head, rest) = to.split_at(1 << 20);
            assert!(rest.len() > 3 << 20 && head != &from[..1 << 20]);
            assert!(*rest == from[1 << 20..to.len()]);
        }
    }
}
