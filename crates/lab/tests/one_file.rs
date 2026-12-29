//! Tries to break the copy of one file at every step.
#![cfg(windows)]

use fiu_core::checkpoint::{Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{Outcome, Rejection, Stage, Verify};
use fiu_lab::faults::{CrashAt, DoAt, FailAt};
use fiu_lab::folder::{Folder, copy, copy_until, sample, temporaries};
use std::fs::{self, File};
use std::io::{ErrorKind, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Command;
use std::{env, os::windows::fs::OpenOptionsExt};

/// Too big to take the short way, where nobody can even open the temporary to write.
const BIG: usize = (1 << 20) + 5;

const BEFORE_PUBLISHING: [Step; 3] = [Step::TemporaryCreated, Step::Copied, Step::Verified];

/// The source is as it was, there is nothing at the destination and no temporary was left.
fn assert_untouched(folder: &Folder, content: &[u8]) {
    assert!(fs::read(folder.join("from")).unwrap() == content, "the source changed");
    assert!(!folder.join("to").exists(), "something has the final name");
    assert_eq!(temporaries(folder.path()), [] as [&Path; 0]);
}

#[test]
fn a_file_arrives_whole() {
    for bytes in [0, 1, 4095, 4096, 5000, 1 << 20, BIG, (9 << 20) + 17] {
        for verify in [Verify::Blake3, Verify::None] {
            let folder = Folder::new();
            let content = sample(bytes);
            fs::write(folder.join("from"), &content).unwrap();
            let report = copy(&folder.join("from"), &folder.join("to"), verify, &Unattended);
            let Outcome::Published { bytes: told, compared, .. } = report.outcome else {
                panic!("{report:?}");
            };
            assert_eq!((told, compared), (bytes as u64, verify == Verify::Blake3));
            assert!(report.leftover.is_none());
            assert!(fs::read(folder.join("to")).unwrap() == content);
            assert!(temporaries(folder.path()).is_empty());
        }
    }
}

#[test]
fn every_step_is_announced_once_and_in_order() {
    let folder = Folder::new();
    fs::write(folder.join("from"), sample(1 << 20)).unwrap();
    struct Log(std::sync::Mutex<Vec<Step>>);
    impl fiu_core::checkpoint::Checkpoint for Log {
        fn reached(&self, step: Step, _: &Path) -> std::io::Result<()> {
            self.0.lock().unwrap().push(step);
            Ok(())
        }
    }
    let log = Log(Default::default());
    copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &log);
    assert_eq!(*log.0.lock().unwrap(), Step::ALL);
}

#[test]
fn a_file_that_appears_at_the_last_moment_is_kept() {
    let folder = Folder::new();
    fs::write(folder.join("from"), "new").unwrap();
    let intruder = DoAt(Step::Verified, |to: &Path| fs::write(to, "sentinel").unwrap());
    let report = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &intruder);
    assert!(matches!(report.outcome, Outcome::Conflict { .. }), "{report:?}");
    assert!(report.leftover.is_none());
    assert_eq!(fs::read_to_string(folder.join("to")).unwrap(), "sentinel");
    assert!(temporaries(folder.path()).is_empty());
}

#[test]
fn a_folder_that_appears_at_the_last_moment_is_kept() {
    let folder = Folder::new();
    fs::write(folder.join("from"), "new").unwrap();
    let intruder = DoAt(Step::Verified, |to: &Path| fs::create_dir(to).unwrap());
    let report = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &intruder);
    println!("{report:?}");
    assert!(!matches!(report.outcome, Outcome::Published { .. }));
    assert!(folder.join("to").is_dir());
    assert!(temporaries(folder.path()).is_empty());
}

#[test]
fn one_altered_byte_is_caught() {
    let folder = Folder::new();
    let content = sample((2 << 20) + 5);
    fs::write(folder.join("from"), &content).unwrap();
    let alter = DoAt(Step::Copied, |to: &Path| {
        let mut file =
            File::options().write(true).open(&temporaries(to.parent().unwrap())[0]).unwrap();
        file.seek(SeekFrom::Start(1 << 20)).unwrap();
        file.write_all(&[!content[1 << 20]]).unwrap();
    });
    let report = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &alter);
    let Outcome::Failed { stage, error, .. } = report.outcome else { panic!("{report:?}") };
    assert_eq!((stage, error.kind()), (Stage::Comparing, ErrorKind::InvalidData));
    assert_untouched(&folder, &content);
}

#[test]
fn a_different_size_is_caught_even_without_comparing() {
    let folder = Folder::new();
    let content = sample(BIG);
    fs::write(folder.join("from"), &content).unwrap();
    let cut = DoAt(Step::Copied, |to: &Path| {
        let path = &temporaries(to.parent().unwrap())[0];
        File::options().write(true).open(path).unwrap().set_len(BIG as u64 - 1).unwrap();
    });
    let report = copy(&folder.join("from"), &folder.join("to"), Verify::None, &cut);
    assert!(
        matches!(report.outcome, Outcome::Failed { stage: Stage::Comparing, .. }),
        "{report:?}"
    );
    assert_untouched(&folder, &content);
}

#[test]
fn a_temporary_swapped_by_somebody_else_is_neither_published_nor_deleted() {
    let folder = Folder::new();
    fs::write(folder.join("from"), sample(BIG)).unwrap();
    let swap = DoAt(Step::Copied, |to: &Path| {
        let path = &temporaries(to.parent().unwrap())[0];
        fs::rename(path, to.with_file_name("moved")).unwrap();
        fs::write(path, "content").unwrap();
    });
    let report = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &swap);
    assert!(matches!(report.outcome, Outcome::Failed { .. }), "{report:?}");
    assert!(!folder.join("to").exists());
    let theirs = temporaries(folder.path());
    assert_eq!(theirs.len(), 1, "we deleted a file that was not ours");
    assert_eq!(fs::read_to_string(&theirs[0]).unwrap(), "content");
}

#[test]
fn cancelling_leaves_nothing_behind() {
    for step in BEFORE_PUBLISHING {
        let folder = Folder::new();
        let content = sample(3 << 20);
        fs::write(folder.join("from"), &content).unwrap();
        let control = Control::new();
        let press = DoAt(step, |_: &Path| control.cancel());
        let report =
            copy_until(&folder.join("from"), &folder.join("to"), Verify::Blake3, &press, &control);
        assert!(matches!(report.outcome, Outcome::Cancelled), "{step:?}: {report:?}");
        assert!(report.leftover.is_none());
        assert_untouched(&folder, &content);
    }
}

#[test]
fn an_error_at_any_step_leaves_nothing_behind() {
    for step in BEFORE_PUBLISHING {
        let folder = Folder::new();
        let content = sample(3 << 20);
        fs::write(folder.join("from"), &content).unwrap();
        let fail = FailAt { step, os_error: 112 };
        let report = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &fail);
        let Outcome::Failed { error, .. } = report.outcome else { panic!("{step:?}: {report:?}") };
        assert_eq!(error.raw_os_error(), Some(112));
        assert!(report.leftover.is_none());
        assert_untouched(&folder, &content);
    }
}

/// Runs this same test in other processes, which kill themselves at each step.
#[test]
fn dying_at_any_step_never_leaves_half_a_file() {
    const FOLDER: &str = "FIU_TEST_CRASH_FOLDER";
    const STEP: &str = "FIU_TEST_CRASH_STEP";
    if let (Some(folder), Ok(step)) = (env::var_os(FOLDER), env::var(STEP)) {
        let folder = Path::new(&folder);
        let step = Step::ALL[step.parse::<usize>().unwrap()];
        copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &CrashAt(step));
        unreachable!("the process should be gone");
    }
    let content = sample(3 << 20);
    for (number, step) in Step::ALL.into_iter().enumerate() {
        let folder = Folder::new();
        fs::write(folder.join("from"), &content).unwrap();
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", "dying_at_any_step_never_leaves_half_a_file"])
            .env(FOLDER, folder.path())
            .env(STEP, number.to_string())
            .output()
            .unwrap()
            .status;
        assert!(!status.success());
        assert!(fs::read(folder.join("from")).unwrap() == content);
        let left = temporaries(folder.path()).len();
        if step == Step::Published {
            assert!(fs::read(folder.join("to")).unwrap() == content);
            assert_eq!(left, 0);
        } else {
            assert!(!folder.join("to").exists(), "{step:?}");
            assert_eq!(left, 1, "{step:?}: the temporary cannot be recognised");
        }
        // Whatever was left does not get in the way of trying again.
        let again = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &Unattended);
        assert_eq!(matches!(again.outcome, Outcome::Published { .. }), step != Step::Published);
        assert!(fs::read(folder.join("to")).unwrap() == content);
    }
}

#[test]
fn a_source_that_is_being_written_is_not_copied() {
    let folder = Folder::new();
    fs::write(folder.join("from"), "half").unwrap();
    let writer = File::options().append(true).open(folder.join("from")).unwrap();
    let report = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &Unattended);
    let Outcome::Failed { stage, error, .. } = report.outcome else { panic!("{report:?}") };
    assert_eq!((stage, error.raw_os_error()), (Stage::OpeningSource, Some(32)));
    drop(writer);
    assert_untouched(&folder, b"half");
}

#[test]
fn the_source_cannot_change_during_the_copy() {
    for step in BEFORE_PUBLISHING {
        let folder = Folder::new();
        fs::write(folder.join("from"), "content").unwrap();
        let from = folder.join("from");
        let meddle = DoAt(step, |_: &Path| {
            assert!(fs::write(&from, "changed").is_err(), "{step:?}: it could be written");
            assert!(fs::remove_file(&from).is_err(), "{step:?}: it could be deleted");
            assert_eq!(fs::read_to_string(&from).unwrap(), "content");
        });
        let report = copy(&from, &folder.join("to"), Verify::Blake3, &meddle);
        assert!(matches!(report.outcome, Outcome::Published { .. }), "{report:?}");
    }
}

#[test]
fn nobody_can_touch_the_temporary_of_a_small_file() {
    let folder = Folder::new();
    fs::write(folder.join("from"), "content").unwrap();
    let meddle = |to: &Path| {
        let path = &temporaries(to.parent().unwrap())[0];
        assert!(fs::write(path, "altered").is_err(), "it could be written");
        assert!(fs::remove_file(path).is_err(), "it could be deleted");
        assert!(fs::rename(path, to.with_file_name("moved")).is_err(), "it could be renamed");
    };
    for step in BEFORE_PUBLISHING {
        let _ = fs::remove_file(folder.join("to"));
        let meddle = DoAt(step, meddle);
        let report = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &meddle);
        assert!(matches!(report.outcome, Outcome::Published { .. }), "{report:?}");
        assert_eq!(fs::read_to_string(folder.join("to")).unwrap(), "content");
    }
}

/// An antivirus that keeps the new file to itself for a moment.
#[test]
fn a_busy_temporary_is_waited_for() {
    let folder = Folder::new();
    fs::write(folder.join("from"), sample(BIG)).unwrap();
    std::thread::scope(|scope| {
        let scan = DoAt(Step::Copied, |to: &Path| {
            let path = &temporaries(to.parent().unwrap())[0];
            let file = File::options().read(true).share_mode(0).open(path).unwrap();
            scope.spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                drop(file);
            });
        });
        let report = copy(&folder.join("from"), &folder.join("to"), Verify::Blake3, &scan);
        assert!(matches!(report.outcome, Outcome::Published { .. }), "{report:?}");
    });
}

#[test]
fn the_same_file_under_another_name_is_rejected() {
    let folder = Folder::new();
    let from = folder.join("from");
    fs::write(&from, "content").unwrap();
    fs::hard_link(&from, folder.join("alias")).unwrap();
    for to in [folder.join("from"), folder.join("FROM"), folder.join("alias")] {
        let report = copy(&from, &to, Verify::Blake3, &Unattended);
        let Outcome::Rejected { reason, .. } = &report.outcome else { panic!("{report:?}") };
        assert!(matches!(reason, Rejection::SameFile), "{report:?}");
    }
    assert_eq!(fs::read_to_string(&from).unwrap(), "content");
}

#[test]
fn what_makes_no_sense_is_rejected_before_creating_anything() {
    let folder = Folder::new();
    fs::write(folder.join("from"), "content").unwrap();
    fs::write(folder.join("other"), "other").unwrap();
    fs::create_dir(folder.join("dir")).unwrap();
    let reject = |from: &str, to: &str| {
        let report = copy(&folder.join(from), &folder.join(to), Verify::Blake3, &Unattended);
        match report.outcome {
            Outcome::Rejected { reason, .. } => format!("{reason:?}"),
            outcome => panic!("{from} -> {to}: {outcome:?}"),
        }
    };
    assert_eq!(reject("missing", "new/to"), "SourceMissing");
    assert_eq!(reject("from", "dir"), "DestinationIsFolder");
    assert_eq!(reject("from", "new/"), "BadName");
    // This would write inside another file without touching its size.
    assert_eq!(reject("from", "other:hidden"), "BadName");
    assert!(!folder.join("new").exists());
    assert_eq!(fs::read_to_string(folder.join("other")).unwrap(), "other");
    assert!(File::open(folder.join("other:hidden")).is_err());
}

/// Such as the note that says that it came from the internet, or whatever another program put there.
#[test]
fn the_other_streams_arrive_and_are_checked_too() {
    for (bytes, stream) in [(9, 40), (BIG, 40), (BIG, (3 << 20) + 11)] {
        let folder = Folder::new();
        fs::write(folder.join("from"), sample(bytes)).unwrap();
        for name in ["from:Zone.Identifier", "from:other"] {
            fs::write(folder.join(name), sample(stream)).unwrap();
        }
        let damage = DoAt(Step::Copied, |file: &Path| {
            let temporary = &temporaries(file.parent().unwrap())[0];
            let mut path = temporary.as_os_str().to_owned();
            path.push(":other");
            let mut other = File::options().write(true).open(path).unwrap();
            other.seek(SeekFrom::End(-3)).unwrap();
            other.write_all(b"!").unwrap();
        });
        let (from, to) = (folder.join("from"), folder.join("to"));
        let report = copy(&from, &to, Verify::Blake3, &damage);
        assert!(
            matches!(&report.outcome, Outcome::Failed { stage: Stage::Comparing, .. }),
            "{report:?}"
        );
        assert_untouched(&folder, &sample(bytes));

        let report = copy(&from, &to, Verify::Blake3, &Unattended);
        assert!(matches!(report.outcome, Outcome::Published { .. }), "{report:?}");
        for name in ["to:Zone.Identifier", "to:other"] {
            assert!(fs::read(folder.join(name)).unwrap() == sample(stream), "{name}");
        }
    }
}
