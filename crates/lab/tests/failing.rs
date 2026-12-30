//! Disks that fail in one place and work in the rest.
#![cfg(windows)]

use fiu_core::checkpoint::Unattended;
use fiu_lab::failing::{FailingDisk, Fault, timed};
use fiu_lab::folder::{Folder, copy_tree, sample};
use std::fs::{self, File};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::IO::CancelSynchronousIo;

#[repr(align(4096))]
struct Room([u8; 1 << 16]);

#[test]
#[ignore = "experiment"]
fn facts() {
    let disk = FailingDisk::create("NTFS", 200).unwrap();
    let contents: Vec<_> = (0..6_u8)
        .map(|n| sample(3_000_000).into_iter().map(|byte| byte ^ (n * 17)).collect::<Vec<_>>())
        .collect();
    let from = disk.root().join("from");
    fs::create_dir(&from).unwrap();
    for (n, content) in contents.iter().enumerate() {
        fs::write(from.join(format!("{n}.bin")), content).unwrap();
    }
    disk.forget_what_was_read().unwrap();
    let folder = Folder::new();
    let bad = &contents[2][983_040..983_040 + 4096];
    println!("fails {}", disk.fail_at(bad, Fault::Unreadable(Duration::from_millis(300))));
    let (summary, took) = timed(|| copy_tree(&from, &folder.join("b"), 1, &Unattended));
    println!(
        "bad sector: {} published in {took:?}, hits {}: {:?}",
        summary.published,
        disk.hits(),
        summary.problems
    );
    let clock = Instant::now();
    let at = |what: &str| println!("{:?} {what}", clock.elapsed());
    thread::spawn(|| {
        thread::sleep(Duration::from_secs(50));
        println!("too long");
        std::process::exit(9);
    });
    for flags in [0x2000_0000, 0] {
        disk.heal();
        at("healed");
        disk.forget_what_was_read().unwrap();
        disk.fail_at(bad, Fault::Silent);
        at("forgotten");
        let (say, said) = channel();
        let path = from.join("2.bin");
        let begun = Instant::now();
        let stuck = thread::spawn(move || {
            let file = File::options().read(true).custom_flags(flags).open(path).unwrap();
            let mut room = Box::new(Room([0; 1 << 16]));
            let result = file.seek_read(&mut room.0, 983_040);
            let _ = say.send((result, begun.elapsed()));
        });
        thread::sleep(Duration::from_secs(2));
        at("cancelling");
        // SAFETY: the thread was not joined.
        let cancelled = unsafe { CancelSynchronousIo(stuck.as_raw_handle()) };
        println!(
            "flags {flags:#x}: cancel says {cancelled}, then {:?}",
            said.recv_timeout(Duration::from_secs(12))
        );
        disk.heal();
        println!(
            "  healed: {:?} at {:?}",
            said.recv_timeout(Duration::from_secs(20)),
            begun.elapsed()
        );
    }
}
