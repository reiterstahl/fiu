//! That the names are really in the drive when a copy ends, and not only in Windows' memory.
//!
//! Unplugging a virtual disk does not tell: Windows writes down what it had pending before letting
//! it go. So this reads the drive below the file system, as it would be found after a power cut.
#![cfg(windows)]

use fiu_core::checkpoint::Unattended;
use fiu_core::control::Control;
use fiu_core::copy::{Outcome, Progress, Verify};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_core::volume;
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::folder::{Folder, copy, copy_tree, sample};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING;

const FILES: usize = 40;

/// The numbers of the files called `q00000.bin` whose name is written in the drive.
fn written(disk: &VirtualDisk) -> HashSet<usize> {
    const SIZE: usize = 32 << 20;
    const PAGE: usize = 4096;
    let mut drive = File::options()
        .read(true)
        .share_mode(7)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(disk.below().unwrap())
        .unwrap();
    // To read it like this, Windows wants the memory aligned too.
    let mut room = vec![0; SIZE + PAGE];
    let start = room.as_ptr().align_offset(PAGE);
    let below = &mut room[start..start + SIZE];
    for piece in below.chunks_mut(4 << 20) {
        drive.read_exact(piece).unwrap();
    }
    let below = &*below;
    let number = |digits: Vec<u8>| str::from_utf8(&digits).ok()?.parse().ok();
    let found = |at: usize| match &below[at..at + 24] {
        [b'q', 0, digits @ .., b'.', 0, b'b', 0, b'i', 0, b'n', 0, _, _, _, _] => {
            number(digits.iter().step_by(2).copied().collect())
        }
        // FAT32 keeps the short ones like this.
        [
            b'Q',
            digits @ ..,
            b' ',
            b' ',
            b'B',
            b'I',
            b'N',
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
        ] => number(digits.to_vec()),
        _ => None,
    };
    // What exFAT deletes keeps its name, with another kind of entry in front of it.
    let is_deleted = |at: usize| below[at - 2..at] == [0x41, 0];
    (2..SIZE - 24).step_by(2).filter(|&at| !is_deleted(at)).filter_map(found).collect()
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn the_names_are_in_the_drive_when_it_ends() {
    for file_system in [FileSystem::ExFat, FileSystem::Ntfs, FileSystem::Fat32] {
        let folder = Folder::new();
        let disk = VirtualDisk::create(file_system, 64).unwrap();
        let root = disk.root().unwrap();
        let check = |what: &str, numbers: std::ops::Range<usize>| {
            let written = written(&disk);
            let missing: Vec<_> = numbers.filter(|number| !written.contains(number)).collect();
            assert!(missing.is_empty(), "{file_system:?}, {what}: {missing:?} are not there");
        };
        let mut next = 0;
        for round in 0..4 {
            let from = folder.join(&format!("from {round}"));
            fs::create_dir_all(from.join("inner")).unwrap();
            let numbers = next..next + FILES;
            for number in numbers.clone() {
                fs::write(from.join(format!("inner/q{number:05}.bin")), sample(900)).unwrap();
            }
            let to = root.join(format!("above/to {round}"));
            let summary = copy_tree(&from, &to, 8, &Unattended);
            assert!(summary.is_complete(), "{summary:?}");
            check("a folder", numbers.clone());

            let one = numbers.end;
            let source = from.join(format!("inner/q{:05}.bin", numbers.start));
            let place = |number| to.join(format!("q{number:05}.bin"));
            let report = copy(&source, &place(one), Verify::Blake3, &Unattended);
            assert!(matches!(report.outcome, Outcome::Published { .. }), "{report:?}");
            check("a file", one..one + 1);

            let store = Store::at(folder.join("store"));
            let wanted = Wanted {
                source: &place(one),
                destination: &place(one + 1),
                only: None,
                moves: true,
                verify: Verify::Blake3,
                jobs: 1,
            };
            let ran = store.begin(&wanted).unwrap().run(
                &Control::new(),
                &Progress::default(),
                None,
                &Unattended,
            );
            assert!(matches!(&ran, Ran::Finished(it) if it.renamed), "{ran:?}");
            check("a new name", one + 1..one + 2);
            next = one + 2;
        }
    }
}

/// NTFS is not here because it writes down what it is going to do before doing it, and from below
/// that is not a name that goes away.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn the_originals_are_gone_from_the_drive_when_a_move_ends() {
    for file_system in [FileSystem::ExFat, FileSystem::Fat32] {
        let folder = Folder::new();
        let disk = VirtualDisk::create(file_system, 64).unwrap();
        let above = disk.root().unwrap().join("above");
        let store = Store::at(folder.join("store"));
        let run = |source: &Path, destination: &Path, only: Option<Vec<OsString>>| {
            let wanted =
                Wanted { source, destination, only, moves: true, verify: Verify::Blake3, jobs: 1 };
            let ran = store.begin(&wanted).unwrap().run(
                &Control::new(),
                &Progress::default(),
                None,
                &Unattended,
            );
            assert!(matches!(&ran, Ran::Finished(it) if it.is_complete()), "{ran:?}");
        };
        for round in 0..4 {
            // A whole folder, whose own name is one of those that can be seen from below.
            let name = format!("q{round:05}.bin");
            let from = above.join(&name);
            fs::create_dir_all(&from).unwrap();
            fs::write(from.join("a.txt"), sample(900)).unwrap();
            volume::settle(&volume::real_path(&from).unwrap()).unwrap();
            assert!(written(&disk).contains(&round), "{file_system:?}: the test cannot see it");
            run(&from, &folder.join(&name), None);
            assert!(!written(&disk).contains(&round), "{file_system:?}, a folder, {round}");

            // Some of the files of a folder that stays.
            let numbers = 100 * (round + 1)..100 * (round + 1) + FILES;
            let names: Vec<OsString> =
                numbers.clone().map(|number| format!("q{number:05}.bin").into()).collect();
            for name in &names {
                fs::write(above.join(name), sample(900)).unwrap();
            }
            volume::settle(&volume::real_path(&above).unwrap()).unwrap();
            assert!(numbers.clone().all(|number| written(&disk).contains(&number)));
            run(&above, &folder.join(&format!("some {round}")), Some(names));
            let written = written(&disk);
            let left: Vec<_> = numbers.filter(|number| written.contains(number)).collect();
            assert!(left.is_empty(), "{file_system:?}, files, {round}: {left:?}");
        }
    }
}
