//! Files that are only in the cloud, as those of OneDrive.
//!
//! The process that plays the cloud sees them in another way than the rest, so Fiu has to run in
//! another one. And Windows only downloads for somebody who has a desktop.
#![cfg(windows)]

use fiu_core::checkpoint::Unattended;
use fiu_core::control::Control;
use fiu_core::copy::{Progress, Verify};
use fiu_core::operation::{Store, Wanted};
use fiu_lab::cloud::Cloud;
use fiu_lab::folder::{Folder, sample};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

struct Scene {
    folder: Folder,
    from: PathBuf,
    cloud: Cloud,
}

impl Scene {
    fn new() -> Self {
        let folder = Folder::new();
        let from = folder.join("from");
        fs::create_dir(&from).unwrap();
        let cloud = Cloud::new(&from).unwrap();
        Self { folder, from, cloud }
    }

    /// Fiu, in another process. What it says, and how long it took.
    fn run(
        &self,
        from: &str,
        to: &std::path::Path,
        moves: bool,
        cancel_after: Option<u64>,
    ) -> (String, Duration) {
        let begun = Instant::now();
        let out = Command::new(env::current_exe().unwrap())
            .args(["--exact", "child", "--nocapture"])
            .env("FIU_CLOUD", self.folder.path())
            .env("FIU_CLOUD_FROM", self.folder.join(from))
            .env("FIU_CLOUD_TO", to)
            .env("FIU_CLOUD_MOVES", if moves { "1" } else { "0" })
            .env("FIU_CLOUD_CANCEL", cancel_after.unwrap_or(0).to_string())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        (String::from_utf8_lossy(&out.stdout).into(), begun.elapsed())
    }
}

#[test]
fn child() {
    let Some(folder) = env::var_os("FIU_CLOUD").map(PathBuf::from) else { return };
    let moves = env::var("FIU_CLOUD_MOVES").unwrap() == "1";
    let cancel: u64 = env::var("FIU_CLOUD_CANCEL").unwrap().parse().unwrap();
    let from = PathBuf::from(env::var_os("FIU_CLOUD_FROM").unwrap());
    let to = PathBuf::from(env::var_os("FIU_CLOUD_TO").unwrap());
    let wanted = Wanted {
        source: &from,
        destination: &to,
        only: None,
        moves,
        verify: Verify::Blake3,
        jobs: 2,
    };
    let (control, begun) = (Control::new(), Instant::now());
    let operation = Store::at(folder.join("state")).begin(&wanted).unwrap();
    thread::scope(|scope| {
        if cancel > 0 {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(cancel));
                control.cancel();
            });
        }
        let ran = operation.run(&control, &Progress::default(), None, &Unattended);
        println!("{:?} {ran:?}", begun.elapsed());
    });
}

#[test]
#[ignore = "experiment"]
fn facts() {
    let away = PathBuf::from("X:\\nube");
    let sizes = [0, 5, 3000, 900_000, 3_000_001, 20_000_003];
    for elsewhere in [true, false] {
        let scene = Scene::new();
        scene.cloud.folder("inner").unwrap();
        for (n, size) in sizes.into_iter().enumerate() {
            scene.cloud.file(&format!("inner/{n}.bin"), sample(size)).unwrap();
        }
        let to = if elsewhere { away.join("a") } else { scene.folder.join("to") };
        println!(
            "elsewhere {elsewhere}: {:?} served {}",
            scene.run("from/inner", &to, true, None),
            scene.cloud.served()
        );
        for (n, size) in sizes.into_iter().enumerate() {
            println!(
                "  {n}: {:?}",
                fs::read(to.join(format!("{n}.bin"))).map(|it| it == sample(size))
            );
        }
        println!("  source {:?}", names(&scene.from.join("inner")));
    }
    let scene = Scene::new();
    let to = away.join("b");
    scene.cloud.file("big.bin", sample(60_000_000)).unwrap();
    scene.cloud.file("small.bin", sample(500_000)).unwrap();
    scene.cloud.go_offline(true);
    println!("offline {:?}", scene.run("from", &to, true, None));
    println!("  source {:?} to {:?}", names(&scene.from), names(&to));
    scene.cloud.go_offline(false);
    scene.cloud.slow_down(Duration::from_millis(150));
    println!(
        "cancel {:?} served {}",
        scene.run("from", &to, true, Some(1000)),
        scene.cloud.served()
    );
    println!("  source {:?} to {:?}", names(&scene.from), names(&to));
    scene.cloud.slow_down(Duration::ZERO);
    println!("again {:?}", scene.run("from", &to, true, None));
    println!(
        "  source {:?} right {}",
        names(&scene.from),
        fs::read(to.join("big.bin")).is_ok_and(|it| it == sample(60_000_000))
    );
}

fn names(folder: &std::path::Path) -> Vec<String> {
    fs::read_dir(folder)
        .map(|all| all.map(|it| it.unwrap().file_name().to_string_lossy().into()).collect())
        .unwrap_or_else(|e| vec![e.to_string()])
}
