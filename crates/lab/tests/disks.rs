//! The bench tests itself: a disk it cannot fill or unplug would prove nothing about the engine.
#![cfg(windows)]

use fiu_lab::disk::{FileSystem, VirtualDisk, free_letter};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};

const WHY: &str = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored";

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn a_disk_is_filled_unplugged_and_cleaned_up() {
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let mut disk = VirtualDisk::create(file_system, 64).expect(WHY);
        let root = disk.root().unwrap();
        fs::write(root.join("kept.txt"), "kept").unwrap();
        File::options().write(true).open(root.join("kept.txt")).unwrap().sync_all().unwrap();

        let filled = disk.fill("filler").unwrap();
        println!("{file_system:?}: {filled} bytes fit in 64 MiB");
        assert!(filled > 32 << 20, "{file_system:?}: only {filled} bytes fit");
        let error = fs::write(root.join("extra"), vec![1; 1 << 20]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::StorageFull, "{error}");
        fs::remove_file(root.join("filler")).unwrap();

        // Unplugged with a file open and being written.
        let mut open = File::create(root.join("open.bin")).unwrap();
        open.write_all(&[1; 4096]).unwrap();
        disk.unplug().unwrap();
        let error = open.write_all(&[2; 4096]).and_then(|()| open.sync_all()).unwrap_err();
        println!("{file_system:?}: writing to a missing disk: {error}");
        assert!(disk.root().is_err());
        drop(open);

        disk.plug().unwrap();
        let root = disk.root().unwrap();
        assert_eq!(fs::read_to_string(root.join("kept.txt")).unwrap(), "kept");

        drop(disk);
        assert!(!root.exists(), "{} is still there", root.display());
    }
    let left: Vec<_> = fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with(&format!("fiu-lab-{}-", std::process::id())))
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

/// The trap Fiu must never fall into: another disk answers at the letter it remembers.
#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn another_disk_can_take_the_letter() {
    let mut ours = VirtualDisk::create(FileSystem::Ntfs, 64).expect(WHY);
    let other = VirtualDisk::create(FileSystem::ExFat, 64).expect(WHY);
    let old = ours.root().unwrap();
    fs::write(old.join("who.txt"), "ours").unwrap();
    fs::write(other.root().unwrap().join("who.txt"), "other").unwrap();
    assert_ne!(ours.volume(), other.volume());

    ours.unplug().unwrap();
    let letter = old.to_str().unwrap().chars().next().unwrap();
    other.set_letter(letter).unwrap();
    assert_eq!(fs::read_to_string(old.join("who.txt")).unwrap(), "other");

    ours.plug().unwrap();
    let new = ours.root().unwrap();
    assert_ne!(new, old);
    assert_eq!(fs::read_to_string(new.join("who.txt")).unwrap(), "ours");
    assert_ne!(free_letter().unwrap(), letter);
}
