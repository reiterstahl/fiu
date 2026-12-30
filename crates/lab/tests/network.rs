//! The same promises, with one side on the network.
#![cfg(windows)]

use fiu_core::checkpoint::{Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{Outcome, Progress, Rejection, Side, TEMPORARY_PREFIX, Trouble, Verify};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_core::win32::is_busy;
use fiu_lab::faults::DoAt;
use fiu_lab::folder::{Folder, contents, copy, copy_tree, sample, temporaries};
use fiu_lab::share::Share;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use std::{fs, thread};

const WHY: &str = "shares folders: FIU_LAB=1, elevated, -- --ignored";

fn wanted<'a>(source: &'a Path, destination: &'a Path, jobs: usize) -> Wanted<'a> {
    Wanted { source, destination, only: None, moves: false, verify: Verify::Blake3, jobs }
}

fn plant(from: &Path) {
    fs::create_dir_all(from.join("inner/deeper")).unwrap();
    for number in 0..12 {
        let folder = from.join(["", "inner", "inner/deeper"][number % 3]);
        fs::write(folder.join(format!("{number}.bin")), sample(number * 3000)).unwrap();
    }
    fs::write(from.join("inner/big"), sample((9 << 20) + 5)).unwrap();
}

#[test]
#[ignore = "shares folders: FIU_LAB=1, elevated, -- --ignored"]
fn everything_arrives_in_both_directions() {
    let folder = Folder::new();
    let share = Share::new(folder.path()).expect(WHY);
    let (from, network) = (folder.join("from"), share.path());
    plant(&from);
    let summary = copy_tree(&from, &network.join("to"), 4, &Unattended);
    assert!(summary.is_complete(), "{summary:?}");
    assert_eq!(summary.compared, 13);
    assert!(contents(&from) == contents(&folder.join("to")));
    let summary = copy_tree(&network.join("to"), &folder.join("back"), 4, &Unattended);
    assert!(summary.is_complete(), "{summary:?}");
    assert!(contents(&from) == contents(&folder.join("back")));

    // And what exists stays as it was, even if it appears at the last moment.
    fs::write(folder.join("one"), "new").unwrap();
    let intruder = DoAt(Step::Verified, |to: &Path| fs::write(to, "sentinel").unwrap());
    let report = copy(&folder.join("one"), &network.join("two"), Verify::Blake3, &intruder);
    assert!(matches!(report.outcome, Outcome::Conflict { .. }), "{report:?}");
    assert_eq!(fs::read_to_string(folder.join("two")).unwrap(), "sentinel");
    assert!(temporaries(folder.path()).is_empty());
}

/// Two names for the same folder, and one of them does not say where it really is.
#[test]
#[ignore = "shares folders: FIU_LAB=1, elevated, -- --ignored"]
fn a_folder_is_not_copied_inside_itself_through_the_network() {
    let folder = Folder::new();
    let from = folder.join("from");
    plant(&from);
    let before = contents(&from);
    let whole = Share::new(&from).expect(WHY);
    for destination in [whole.path(), whole.path().join("new")] {
        let summary = copy_tree(&from, &destination, 2, &Unattended);
        println!("{summary:?}");
        assert!(matches!(summary.rejected, Some((_, Rejection::Overlap))));
        assert!(contents(&from) == before);
    }
    let inner = Share::new(&from.join("inner")).expect(WHY);
    let summary = copy_tree(&from, &inner.path().join("new"), 2, &Unattended);
    println!("{summary:?}");
    // From outside nobody can tell, but it stops when it runs into itself.
    assert_eq!(summary.errors, 1);
    assert!(matches!(summary.problems[0].trouble, Trouble::Unsuitable(Rejection::Overlap)));
    assert!(!from.join("inner/new/inner/new").exists(), "it went in circles");
}

/// Runs it until the end. When a share is deleted, sometimes its server never lets go of what was
/// open. That is told, and it does not hold back the rest: another day it will be deleted.
fn insist(again: impl Fn() -> Ran) {
    let begun = Instant::now();
    loop {
        match again() {
            Ran::Finished(summary) => {
                assert!(summary.is_complete(), "{summary:?}");
                return;
            }
            Ran::Halfway(summary, None) => {
                let all = |test: fn(&Trouble) -> bool| {
                    summary.lost.is_none() && summary.problems.iter().all(|it| test(&it.trouble))
                };
                if all(|it| matches!(it, Trouble::Leftover(error) if is_busy(error))) {
                    println!("the server is still holding {}", summary.problems.len());
                    return;
                }
                let is_held =
                    all(|it| matches!(it, Trouble::Failed { error, .. } if is_busy(error)));
                assert!(is_held && begun.elapsed() < Duration::from_secs(60), "{summary:?}");
                thread::sleep(Duration::from_secs(1));
            }
            ran => panic!("{ran:?}"),
        }
    }
}

/// Everything with a final name. What the server is holding cannot even be read.
fn whole(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let (mut found, mut pending) = (Vec::new(), vec![folder.to_owned()]);
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if !path.file_name().unwrap().to_str().unwrap().starts_with(TEMPORARY_PREFIX) {
                let content = fs::read(&path).unwrap();
                found.push((path.strip_prefix(folder).unwrap().to_owned(), content));
            }
        }
    }
    found.sort();
    found
}

#[test]
#[ignore = "shares folders: FIU_LAB=1, elevated, -- --ignored"]
fn a_server_that_goes_away_in_the_middle_of_a_file() {
    for side in [Side::Destination, Side::Source] {
        let folder = Folder::new();
        let (from, to) = (folder.join("from"), folder.join("to"));
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(from.join("big.iso"), sample((60 << 20) + 9)).unwrap();
        // When the server is this same computer, Windows may go on reading what was already open.
        // This one is not.
        fs::write(from.join("later"), "it comes after").unwrap();
        let share = Share::new(if side == Side::Source { &from } else { &to }).expect(WHY);
        let (source, destination) = match side {
            Side::Source => (share.path().to_owned(), to.clone()),
            Side::Destination => (from.clone(), share.path().to_owned()),
        };
        let store = Store::at(folder.join("state"));
        let operation = store.begin(&wanted(&source, &destination, 1)).unwrap();
        let (control, progress) = (Control::new(), Progress::default());
        let ran = thread::scope(|scope| {
            scope.spawn(|| {
                while !progress.look().active.iter().any(|file| file.copied > 25 << 20) {
                    thread::yield_now();
                }
                // Or it may end before Windows gets to close it.
                control.pause();
                share.close().unwrap();
                control.go_on();
            });
            operation.run(&control, &progress, None, &Unattended)
        });
        let Ran::Halfway(summary, _) = ran else { panic!("{ran:?}") };
        assert_eq!(summary.lost, Some(side), "{summary:?}");
        assert!(summary.problems.is_empty(), "{summary:?}");
        share.open().unwrap();
        let id = store.unfinished().unwrap()[0].id;
        let progress = Progress::default();
        insist(|| store.resume(id).unwrap().run(&Control::new(), &progress, None, &Unattended));
        println!("without its {side:?}: it kept {} MiB", progress.look().kept_bytes >> 20);
        assert!(whole(&from) == whole(&to));
    }
}

#[test]
#[ignore = "shares folders: FIU_LAB=1, elevated, -- --ignored"]
fn a_server_that_goes_away_is_waited_for() {
    let folder = Folder::new();
    let (from, there) = (folder.join("from"), folder.join("there"));
    plant(&from);
    fs::create_dir(&there).unwrap();
    let share = Share::new(&there).expect(WHY);
    let store = Store::at(folder.join("state"));
    let left = AtomicUsize::new(5);
    let close = DoAt(Step::Published, |_: &Path| {
        if left.fetch_sub(1, Ordering::Relaxed) == 1 {
            share.close().unwrap();
        }
    });
    let run = |checkpoint| {
        let operation = store.begin(&wanted(&from, &share.path().join("to"), 2)).unwrap();
        operation.run(&Control::new(), &Progress::default(), None, checkpoint)
    };
    let ran = run(&close);
    println!("{ran:?}");
    let Ran::Halfway(summary, _) = ran else { panic!() };
    assert_eq!(summary.lost, Some(Side::Destination));
    assert!(summary.problems.is_empty());

    let id = store.unfinished().unwrap()[0].id;
    let again = || {
        let operation = store.resume(id).unwrap();
        operation.run(&Control::new(), &Progress::default(), None, &Unattended)
    };
    assert!(matches!(again(), Ran::Missing(Side::Destination)));
    share.open().unwrap();
    insist(again);
    assert!(whole(&from) == whole(&there.join("to")));
}
