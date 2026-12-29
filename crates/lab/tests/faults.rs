//! The faults are tried on a stand-in for the engine, which does not exist yet.

use fiu_core::checkpoint::{Checkpoint, Step, Unattended};
use fiu_lab::faults::{CrashAt, FailAt, pause_at};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use std::{env, io, thread};

/// Goes through every step, writing down the ones it completed.
fn walk(checkpoint: &dyn Checkpoint, done: &Mutex<Vec<Step>>) -> io::Result<()> {
    for step in Step::ALL {
        checkpoint.reached(step, Path::new("file"))?;
        done.lock().unwrap().push(step);
    }
    Ok(())
}

#[test]
fn unattended_goes_all_the_way() {
    let done = Mutex::default();
    walk(&Unattended, &done).unwrap();
    assert_eq!(*done.lock().unwrap(), Step::ALL);
}

#[test]
fn an_error_can_be_injected_at_every_step() {
    for (position, step) in Step::ALL.into_iter().enumerate() {
        let done = Mutex::default();
        let error = walk(&FailAt { step, os_error: 112 }, &done).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(112));
        assert_eq!(*done.lock().unwrap(), Step::ALL[..position]);
    }
}

#[test]
fn the_engine_can_be_held_at_an_exact_step() {
    for (position, step) in Step::ALL.into_iter().enumerate() {
        let done = Mutex::default();
        let (checkpoint, held) = pause_at(step);
        thread::scope(|scope| {
            let engine = scope.spawn(|| walk(&checkpoint, &done));
            held.wait(Duration::from_secs(30)).unwrap();
            assert_eq!(*done.lock().unwrap(), Step::ALL[..position]);
            held.resume();
            engine.join().unwrap().unwrap();
        });
        assert_eq!(*done.lock().unwrap(), Step::ALL);
    }
}

/// Runs this same test in another process, which kills itself halfway.
#[test]
fn a_crash_leaves_no_time_to_clean_up() {
    const CHILD: &str = "FIU_LAB_CRASH_MARK";
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    if let Some(mark) = env::var_os(CHILD) {
        std::fs::write(&mark, "left behind").unwrap();
        let _cleanup = Cleanup(mark.into());
        walk(&CrashAt(Step::Copied), &Mutex::default()).unwrap();
        unreachable!("the process should be gone");
    }
    let mark = env::temp_dir().join(format!("fiu-crash-{}", std::process::id()));
    let status = Command::new(env::current_exe().unwrap())
        .args(["--exact", "a_crash_leaves_no_time_to_clean_up"])
        .env(CHILD, &mark)
        .output()
        .unwrap()
        .status;
    assert!(!status.success());
    assert_eq!(std::fs::read_to_string(&mark).unwrap(), "left behind");
    std::fs::remove_file(&mark).unwrap();
}
