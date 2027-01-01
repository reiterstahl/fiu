//! Disks that take long but work. They are not the same as one that stopped answering: whoever looks
//! has to be able to tell them apart.
#![cfg(windows)]

use fiu_core::checkpoint::Unattended;
use fiu_core::control::Control;
use fiu_core::copy::{Progress, Request, Snapshot, Summary, Verify, copy};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_lab::failing::{FailingDisk, Fault, timed};
use fiu_lab::folder::{Folder, sample};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{fs, thread};

/// Windows asks for some 200 KB each time, so this is about 7 MB/s.
const SLOW: Fault = Fault::Slow(Duration::from_millis(25));
const BIG: usize = 60_000_000;
/// Too small for Fiu to write it on its own: Windows keeps all of it in memory, and then sends it.
const MEDIUM: usize = 15_000_000;

/// What somebody would have seen during a copy.
#[derive(Debug, Default)]
struct Seen {
    silent: bool,
    settling: bool,
    /// The longest time with everything still.
    still: Duration,
}

/// Copies while it looks all the time. `each` gets what there is to see.
fn watched(request: &Request, each: impl Fn(&Snapshot) + Sync) -> (Summary, Seen) {
    let is_over = AtomicBool::new(false);
    thread::scope(|scope| {
        let watch = scope.spawn(|| {
            let (mut seen, mut last) = (Seen::default(), ((0, 0), Instant::now()));
            while !is_over.load(Ordering::SeqCst) {
                let now = request.progress.look();
                each(&now);
                seen.silent |= now.silent;
                seen.settling |= now.settling;
                let reached = (now.copied_bytes, now.compared_bytes);
                if reached != last.0 {
                    last = (reached, Instant::now());
                }
                seen.still = seen.still.max(last.1.elapsed());
                thread::sleep(Duration::from_millis(50));
            }
            seen
        });
        let summary = copy(request);
        is_over.store(true, Ordering::SeqCst);
        (summary, watch.join().unwrap())
    })
}

/// A folder with one file, in a disk that is about to be slow or not.
fn plant(from: &Path, size: usize) -> Vec<u8> {
    let content = sample(size);
    fs::create_dir(from).unwrap();
    fs::write(from.join("file.bin"), &content).unwrap();
    content
}

/// Copies one file inside a slow disk, and looks at what was told.
fn a_slow_copy(file_system: &str, size: usize, slow: Fault, verify: Verify) -> Seen {
    let disk = FailingDisk::create(file_system, 200).unwrap();
    let (from, to) = (disk.root().join("from"), disk.root().join("to"));
    let content = plant(&from, size);
    disk.forget_what_was_read().unwrap();
    disk.fail_everywhere(slow);
    let (control, progress) = (Control::new(), Progress::default());
    let request = Request { verify, ..Request::new(&from, &to, &control, &progress) };
    let ((summary, seen), took) = timed(|| watched(&request, |_| ()));
    println!("{file_system}, {size} bytes, {verify:?}: {took:?}, {seen:?}");
    assert_eq!((summary.published, summary.errors), (1, 0), "{:?}", summary.problems);
    assert!(!seen.silent, "it was working all the time");
    disk.heal();
    assert!(fs::read(to.join("file.bin")).unwrap() == content);
    seen
}

#[test]
#[ignore = "needs administrator permission"]
fn a_big_file_moves_all_the_time_on_ntfs() {
    let seen = a_slow_copy("NTFS", BIG, SLOW, Verify::Blake3);
    assert!(seen.still < Duration::from_secs(3), "{seen:?}");
}

#[test]
#[ignore = "needs administrator permission"]
fn a_big_file_moves_all_the_time_on_exfat() {
    let seen = a_slow_copy("exFAT", BIG, SLOW, Verify::Blake3);
    assert!(seen.still < Duration::from_secs(3), "{seen:?}");
}

/// There is nothing to count while the drive writes down what Windows had in memory, but it is not
/// silent, and it is told.
#[test]
#[ignore = "needs administrator permission"]
fn what_windows_still_has_to_write_is_told() {
    let slow = Fault::SlowToWrite(Duration::from_millis(100));
    assert!(a_slow_copy("NTFS", MEDIUM, slow, Verify::Blake3).settling);
}

#[test]
#[ignore = "needs administrator permission"]
fn without_checking_a_slow_disk_is_not_silent_either() {
    a_slow_copy("exFAT", BIG, SLOW, Verify::None);
}

/// It stops answering in the middle of a big file, or while the last of it is written down. In both
/// cases it is told soon, and nobody has to wait to get out.
#[test]
#[ignore = "needs administrator permission"]
fn a_destination_that_really_stops_is_told_and_can_be_left() {
    for (file_system, size) in [("NTFS", BIG), ("exFAT", MEDIUM)] {
        let disk = FailingDisk::create(file_system, 200).unwrap();
        let folder = Folder::new();
        let (from, to) = (folder.join("from"), disk.root().join("to"));
        plant(&from, size);
        disk.fail_everywhere(SLOW);
        let (control, progress) = (Control::new(), Progress::default());
        let request = Request::new(&from, &to, &control, &progress);
        let (silenced, told) = (OnceLock::new(), OnceLock::new());
        let (summary, seen) = watched(&request, |now| {
            if now.copied_bytes >= size.min(20_000_000) as u64 {
                silenced.get_or_init(|| {
                    disk.fail_everywhere(Fault::Silent);
                    Instant::now()
                });
            }
            if now.silent && told.set(Instant::now()).is_ok() {
                control.cancel();
            }
        });
        let (silenced, told) = (silenced.get().unwrap(), told.get().unwrap());
        let (notice, left) = (told.duration_since(*silenced), told.elapsed());
        println!(
            "{file_system}, {size} bytes: told after {notice:?}, left after {left:?}, {seen:?}"
        );
        assert!(summary.cancelled && summary.published == 0, "{summary:?}");
        assert!(notice < Duration::from_secs(8), "{notice:?}");
        assert!(left < Duration::from_secs(7), "{left:?}");
    }
}

/// On these, Windows fills with zeros whatever was not written yet before it closes a file. In a slow
/// drive that is the whole rest of it.
#[test]
#[ignore = "needs administrator permission"]
fn postponing_does_not_wait_for_the_rest_of_the_file() {
    for file_system in ["FAT32", "exFAT"] {
        let disk = FailingDisk::create(file_system, 300).unwrap();
        let folder = Folder::new();
        let (from, to) = (folder.join("from"), disk.root().join("to"));
        let content = plant(&from, 200_000_000);
        disk.fail_everywhere(SLOW);
        let store = Store::at(folder.join("state"));
        let wanted = Wanted {
            source: &from,
            destination: &to,
            only: None,
            moves: false,
            verify: Verify::Blake3,
            jobs: 1,
        };
        let run = |stop_at: u64| {
            let (control, progress) = (Control::new(), Progress::default());
            let operation = store.begin(&wanted).unwrap();
            thread::scope(|scope| {
                let running = scope.spawn(|| operation.run(&control, &progress, None, &Unattended));
                while progress.look().copied_bytes < stop_at && !running.is_finished() {
                    thread::sleep(Duration::from_millis(20));
                }
                let asked = Instant::now();
                if !running.is_finished() {
                    control.postpone();
                }
                (running.join().unwrap(), asked.elapsed(), progress.look())
            })
        };
        let (ran, left, _) = run(20_000_000);
        println!("{file_system}: left after {left:?}");
        assert!(matches!(ran, Ran::Halfway(_, None)), "{ran:?}");
        // It still has to give back the room, which is a lot of work in a disk as small as this one.
        assert!(left < Duration::from_secs(10), "{left:?}");

        disk.heal();
        let (ran, _, now) = run(u64::MAX);
        assert!(matches!(&ran, Ran::Finished(summary) if summary.published == 1), "{ran:?}");
        assert!(now.kept_bytes >= 19_000_000, "what was already there counts: {now:?}");
        assert!(fs::read(to.join("file.bin")).unwrap() == content);
    }
}

/// Both files are fine, but everything waits for its turn in the same disk, and a single block may
/// take longer than what is given to a damaged one.
#[test]
#[ignore = "needs administrator permission"]
fn nothing_is_skipped_in_a_disk_that_crawls() {
    let disk = FailingDisk::create("NTFS", 200).unwrap();
    let (from, to) = (disk.root().join("from"), disk.root().join("to"));
    fs::create_dir(&from).unwrap();
    let files = ["one", "two"].map(|name| from.join(name));
    let content = sample(20_000_000);
    files.iter().for_each(|file| fs::write(file, &content).unwrap());
    disk.forget_what_was_read().unwrap();
    // Only what is inside them is left to read.
    files.iter().for_each(|file| assert!(file.metadata().is_ok()));
    disk.fail_everywhere(Fault::Slow(Duration::from_millis(1800)));
    let (control, progress) = (Control::new(), Progress::default());
    let request = Request { jobs: 2, ..Request::new(&from, &to, &control, &progress) };
    let summary = thread::scope(|scope| {
        scope.spawn(|| {
            // Long enough to lose patience with either of them.
            thread::sleep(Duration::from_secs(90));
            disk.heal();
        });
        copy(&request)
    });
    assert_eq!((summary.published, summary.errors), (2, 0), "{:?}", summary.problems);
    assert!(["one", "two"].iter().all(|name| fs::read(to.join(name)).unwrap() == content));
}
