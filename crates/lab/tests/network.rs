//! The same promises, with one side on the network.
#![cfg(windows)]

use fiu_core::checkpoint::{Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{Outcome, Progress, Rejection, Side, Trouble, Verify};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_lab::faults::DoAt;
use fiu_lab::folder::{Folder, contents, copy, copy_tree, sample, temporaries};
use fiu_lab::share::Share;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

const WHY: &str = "shares folders: FIU_LAB=1, elevated, -- --ignored";

fn wanted<'a>(source: &'a Path, destination: &'a Path, jobs: usize) -> Wanted<'a> {
    Wanted { source, destination, only: None, verify: Verify::Blake3, jobs }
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
    let ran = again();
    let Ran::Finished(summary) = ran else { panic!("{ran:?}") };
    assert!(summary.is_complete() && summary.confirmed >= 1, "{summary:?}");
    assert!(contents(&from) == contents(&there.join("to")));
}
