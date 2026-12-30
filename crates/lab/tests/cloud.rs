//! Files that are only in the cloud, as those of OneDrive.
//!
//! The process that plays the cloud sees them in another way than the rest, so Fiu has to run in
//! another one. And Windows only downloads for somebody who has a desktop.
#![cfg(windows)]

use fiu_core::checkpoint::Unattended;
use fiu_core::control::Control;
use fiu_core::copy::{Doing, Progress, Stage, Trouble, Verify};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_lab::cloud::Cloud;
use fiu_lab::folder::{Folder, sample};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use std::{env, fs, thread};

const SIZES: [usize; 6] = [0, 5, 3000, 900_000, 3_000_001, 20_000_003];

struct Scene {
    folder: Folder,
    from: PathBuf,
    cloud: Cloud,
}

impl Scene {
    fn new() -> Self {
        let folder = Folder::new();
        // Windows does not let anybody move the folder that is in the cloud, but it does with those
        // inside it.
        fs::create_dir(folder.join("cloud")).unwrap();
        let cloud = Cloud::new(&folder.join("cloud")).unwrap();
        cloud.folder("from").unwrap();
        Self { from: folder.join("cloud/from"), folder, cloud }
    }

    fn plant(&self, sizes: &[usize]) {
        for (n, &size) in sizes.iter().enumerate() {
            self.cloud.file(&format!("from/{n}.bin"), sample(size)).unwrap();
        }
    }

    /// Fiu, in another process. Its first line is what it did.
    fn run(&self, moves: bool, cancel_after: Option<u64>) -> String {
        let out = Command::new(env::current_exe().unwrap())
            .args(["--exact", "child", "--nocapture"])
            .env("FIU_CLOUD", self.folder.path())
            .env("FIU_CLOUD_MOVES", if moves { "1" } else { "0" })
            .env("FIU_CLOUD_CANCEL", cancel_after.unwrap_or(0).to_string())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.lines().find_map(|line| line.strip_prefix("ran ")).unwrap().to_owned()
    }

    #[track_caller]
    fn assert_arrived(&self, sizes: &[usize]) {
        for (n, &size) in sizes.iter().enumerate() {
            let copy = self.folder.join(&format!("to/{n}.bin"));
            assert!(fs::read(&copy).unwrap() == sample(size), "{n}");
            let date = fs::metadata(&copy).unwrap().modified().unwrap();
            assert_eq!(date, SystemTime::UNIX_EPOCH + Duration::from_secs(1_577_836_800));
        }
    }
}

#[test]
fn child() {
    let Some(folder) = env::var_os("FIU_CLOUD").map(PathBuf::from) else { return };
    let cancel: u64 = env::var("FIU_CLOUD_CANCEL").unwrap().parse().unwrap();
    let wanted = Wanted {
        source: &folder.join("cloud/from"),
        destination: &folder.join("to"),
        only: None,
        moves: env::var("FIU_CLOUD_MOVES").unwrap() == "1",
        verify: Verify::Blake3,
        jobs: 2,
    };
    let (control, progress, seen) = (Control::new(), Progress::default(), Mutex::new(0));
    let operation = Store::at(folder.join("state")).begin(&wanted).unwrap();
    let begun = Instant::now();
    let is_over = AtomicBool::new(false);
    let ran = thread::scope(|scope| {
        scope.spawn(|| {
            while !is_over.load(Ordering::Relaxed) {
                let now = progress.look();
                if now.active.iter().any(|file| file.doing == Doing::Downloading) {
                    let mut seen = seen.lock().unwrap();
                    *seen = now.away_bytes.max(*seen);
                }
                if cancel > 0 && begun.elapsed() > Duration::from_millis(cancel) {
                    control.cancel();
                }
                thread::sleep(Duration::from_millis(5));
            }
        });
        let ran = operation.run(&control, &progress, None, &Unattended);
        is_over.store(true, Ordering::Relaxed);
        ran
    });
    let took = begun.elapsed().as_millis();
    assert_eq!(progress.look().away_bytes, 0);
    let (how, it) = match &ran {
        Ran::Finished(it) => ("finished", it),
        Ran::Halfway(it, _) => ("halfway", it),
        Ran::Missing(_) => panic!("{ran:?}"),
    };
    let is_download =
        |trouble: &Trouble| matches!(trouble, Trouble::Failed { stage: Stage::Downloading, .. });
    let why = it.problems.iter().filter(|problem| is_download(&problem.trouble)).count();
    println!(
        "ran {how} published {} errors {} downloads {why} removed {} cancelled {}; {took} ms, {} pending",
        it.published,
        it.errors,
        it.removed,
        it.cancelled,
        seen.into_inner().unwrap()
    );
}

/// Windows does not download anything for whoever has no desktop, as over SSH.
fn has_desktop() -> bool {
    let scene = Scene::new();
    scene.plant(&[5]);
    let is_there = scene.run(false, None).starts_with("finished");
    if !is_there {
        println!("SKIPPED: Windows does not download for this session");
    }
    is_there
}

#[test]
#[ignore = "pretends to be a cloud, and needs a desktop: -- --ignored"]
fn files_in_the_cloud_are_copied_and_moved() {
    if !has_desktop() {
        return;
    }
    for moves in [false, true] {
        let scene = Scene::new();
        scene.plant(&SIZES);
        let said = scene.run(moves, None);
        assert!(said.starts_with("finished"), "{said}");
        scene.assert_arrived(&SIZES);
        assert_eq!(scene.from.exists(), !moves);
    }
}

#[test]
#[ignore = "pretends to be a cloud, and needs a desktop: -- --ignored"]
fn a_download_can_be_stopped_and_tried_again() {
    if !has_desktop() {
        return;
    }
    let sizes = [60_000_000, 500_000];
    let scene = Scene::new();
    scene.plant(&sizes);

    scene.cloud.go_offline(true);
    let said = scene.run(false, None);
    assert!(said.starts_with("halfway published 0 errors 2 downloads 2"), "{said}");
    assert!(fs::read_dir(scene.folder.join("to")).unwrap().next().is_none());

    // It takes 9 seconds, and one is enough to change their mind.
    scene.cloud.go_offline(false);
    scene.cloud.slow_down(Duration::from_millis(150));
    let begun = Instant::now();
    let said = scene.run(false, Some(1000));
    assert!(said.contains("cancelled true") && !said.contains(" 0 pending"), "{said}");
    assert!(begun.elapsed() < Duration::from_secs(3), "{said}");
    assert!(!scene.folder.join("to/0.bin").exists());

    scene.cloud.slow_down(Duration::ZERO);
    let said = scene.run(false, None);
    assert!(said.starts_with("finished"), "{said}");
    scene.assert_arrived(&sizes);
}
