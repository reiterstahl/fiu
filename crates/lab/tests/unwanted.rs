//! What the person takes out of a copy while it is running, and what they put back.
#![cfg(windows)]

use fiu_core::checkpoint::{Checkpoint, Step, Unattended};
use fiu_core::control::Control;
use fiu_core::copy::{Clash, Decision, Judge, Progress, Request, Snapshot, Unwanted, Verify, copy};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::faults::DoAt;
use fiu_lab::folder::{Folder, contents, sample, temporaries};
use std::fs::{self, File, FileTimes};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use std::{env, thread};

const BIG: usize = (40 << 20) + 7;

struct Scene {
    folder: Folder,
    from: PathBuf,
    to: PathBuf,
}

/// Nothing should be asked: whoever answers this finds out what went wrong.
struct Nobody;

impl Judge for Nobody {
    fn decide(&self, clash: &Clash) -> Option<Decision> {
        panic!("it asked about {}", clash.path.display())
    }
}

impl Scene {
    fn new() -> Self {
        let folder = Folder::new();
        let (from, to) = (folder.join("from"), folder.join("to"));
        fs::create_dir_all(from.join("inner/deeper")).unwrap();
        fs::create_dir(from.join("bare")).unwrap();
        for name in ["a.txt", "b.txt", "inner/c.txt", "inner/d.txt", "inner/deeper/e.txt"] {
            fs::write(from.join(name), sample(9000 + name.len())).unwrap();
        }
        fs::write(from.join("inner/big.bin"), sample(BIG)).unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        for name in ["inner/deeper", "inner", "bare", ""] {
            let times = FileTimes::new().set_created(old).set_modified(old);
            // Writing attributes, on something that may be a folder.
            let options = File::options().access_mode(0x100).custom_flags(0x0200_0000).clone();
            options.open(from.join(name)).unwrap().set_times(times).unwrap();
        }
        Self { folder, from, to }
    }

    fn store(&self) -> Store {
        Store::at(self.folder.join("state"))
    }

    fn run(
        &self,
        moves: bool,
        unwanted: Option<&Unwanted>,
        control: &Control,
        checkpoint: &dyn Checkpoint,
    ) -> (Ran, Snapshot) {
        let progress = Progress::default();
        let wanted = Wanted {
            source: &self.from,
            destination: &self.to,
            only: None,
            moves,
            verify: Verify::Blake3,
            jobs: 1,
        };
        let operation = self.store().begin(&wanted).unwrap();
        let ran =
            operation.run_among(None, unwanted, control, &progress, Some(&Nobody), checkpoint);
        let now = progress.look();
        if let (Some(unwanted), Ran::Finished(summary)) = (unwanted, &ran)
            && !summary.renamed
        {
            // What the window tells about the whole folder has to match the totals.
            let whole = unwanted.tally(Path::new(""));
            let arrived = now.published_files + now.confirmed_files;
            assert_eq!((whole.files, whole.bytes), (now.found_files, now.found_bytes));
            assert_eq!(whole.arrived, arrived);
        }
        (ran, now)
    }

    /// Everything that there is at the destination, and nothing else.
    fn assert_arrived(&self, names: &[&str]) {
        let mut there: Vec<_> = contents(&self.to)
            .into_iter()
            .filter(|(_, content)| content.is_some())
            .map(|(path, _)| path.to_string_lossy().replace('\\', "/"))
            .collect();
        there.sort();
        let mut names = names.to_vec();
        names.sort_unstable();
        assert_eq!(there, names);
        for name in names {
            assert!(fs::read(self.to.join(name)).unwrap() == self.original(name), "{name}");
        }
        assert_eq!(temporaries(self.folder.path()), [] as [PathBuf; 0]);
    }

    fn original(&self, name: &str) -> Vec<u8> {
        if name.ends_with(".bin") { sample(BIG) } else { sample(9000 + name.len()) }
    }

    fn assert_same_dates(&self, folders: &[&str]) {
        for name in folders {
            let date = |root: &Path| fs::metadata(root.join(name)).unwrap().last_write_time();
            let apart = date(&self.from).abs_diff(date(&self.to));
            assert!(apart <= 20_000_000, "{name:?} is {apart} apart");
        }
    }
}

fn path(name: &str) -> PathBuf {
    name.split('/').collect()
}

const ALL: [&str; 6] =
    ["a.txt", "b.txt", "inner/c.txt", "inner/d.txt", "inner/deeper/e.txt", "inner/big.bin"];

#[test]
fn what_was_taken_out_before_does_not_arrive() {
    let scene = Scene::new();
    let unwanted = Unwanted::default();
    for name in ["a.txt", "inner"] {
        assert!(unwanted.take_out(&path(name)));
    }
    assert!(unwanted.put_back(&path("inner/deeper")));
    let (ran, now) = scene.run(false, Some(&unwanted), &Control::new(), &Unattended);
    assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
    scene.assert_arrived(&["b.txt", "inner/deeper/e.txt"]);
    assert_eq!((now.found_files, now.published_files), (2, 2));
    assert!(!unwanted.put_back(&path("a.txt")), "it is over");
}

#[test]
fn a_file_is_taken_out_while_it_is_copied_and_the_rest_goes_on() {
    let scene = Scene::new();
    let unwanted = Unwanted::default();
    let take = DoAt(Step::TemporaryCreated, |file: &Path| {
        if file.ends_with("big.bin") {
            assert!(unwanted.take_out(&path("inner/big.bin")));
        }
    });
    let (ran, now) = scene.run(false, Some(&unwanted), &Control::new(), &take);
    assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
    scene.assert_arrived(&ALL[..5]);
    assert_eq!((now.found_files, now.published_files), (5, 5));
    assert_eq!(now.copied_bytes, now.found_bytes);
    assert!(scene.from.join("inner/big.bin").exists());
}

#[test]
fn what_is_put_back_after_its_turn_goes_at_the_end_and_nobody_is_asked() {
    let scene = Scene::new();
    let unwanted = Unwanted::default();
    for name in ["a.txt", "bare"] {
        unwanted.take_out(&path(name));
    }
    let is_done = AtomicBool::new(false);
    let change = DoAt(Step::TemporaryCreated, |file: &Path| {
        if file.ends_with("d.txt") && !is_done.swap(true, Ordering::Relaxed) {
            // Part of it had arrived, one is halfway, and nobody has seen the rest.
            assert!(unwanted.take_out(&path("inner")));
        } else if file.ends_with("b.txt") {
            assert!(unwanted.put_back(&path("a.txt")));
        }
    });
    // Windows gives the names in order, and `b.txt` goes before `inner`.
    let back = DoAt(Step::Published, |file: &Path| {
        if file.ends_with("a.txt") {
            assert!(unwanted.put_back(&path("inner")));
            assert!(unwanted.put_back(&path("bare")));
        }
    });
    let both = Both(&change, &back);
    let (ran, now) = scene.run(false, Some(&unwanted), &Control::new(), &both);
    assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
    scene.assert_arrived(&ALL);
    assert!(scene.to.join("bare").is_dir());
    assert_eq!((now.found_files, now.published_files), (6, 6));
    scene.assert_same_dates(&["", "inner", "inner/deeper", "bare"]);
}

struct Both<'a>(&'a dyn Checkpoint, &'a dyn Checkpoint);

impl Checkpoint for Both<'_> {
    fn reached(&self, step: Step, file: &Path) -> std::io::Result<()> {
        self.0.reached(step, file)?;
        self.1.reached(step, file)
    }
}

#[test]
fn it_is_remembered_another_day_and_can_still_be_put_back() {
    let scene = Scene::new();
    let (unwanted, control) = (Unwanted::default(), Control::new());
    let stop = DoAt(Step::Published, |file: &Path| {
        if file.ends_with("a.txt") {
            unwanted.take_out(&path("inner/big.bin"));
            unwanted.take_out(&path("inner/deeper"));
            unwanted.take_out(&path("b.txt"));
            control.postpone();
        }
    });
    let (ran, _) = scene.run(false, Some(&unwanted), &control, &stop);
    assert!(matches!(ran, Ran::Halfway(..)), "{ran:?}");
    // Between one run and the next it can change too.
    assert!(unwanted.put_back(&path("b.txt")));
    let id = scene.store().unfinished().unwrap()[0].id;
    scene.store().resume(id).unwrap().note(&unwanted);

    let another = Unwanted::default();
    let back = DoAt(Step::Published, |file: &Path| {
        if file.ends_with("d.txt") {
            assert_eq!(another.list(), [path("inner/big.bin"), path("inner/deeper")]);
            assert!(another.put_back(&path("inner/deeper")));
        }
    });
    let (ran, _) = scene.run(false, Some(&another), &Control::new(), &back);
    assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
    scene.assert_arrived(&ALL[..5]);
}

#[test]
fn whoever_does_not_know_about_it_respects_it_all_the_same() {
    let scene = Scene::new();
    let (unwanted, control) = (Unwanted::default(), Control::new());
    unwanted.take_out(&path("inner/big.bin"));
    let stop = DoAt(Step::Published, |_: &Path| control.postpone());
    let (ran, _) = scene.run(false, Some(&unwanted), &control, &stop);
    assert!(matches!(ran, Ran::Halfway(..)), "{ran:?}");
    let (ran, _) = scene.run(false, None, &Control::new(), &Unattended);
    assert!(matches!(&ran, Ran::Finished(_)), "{ran:?}");
    scene.assert_arrived(&ALL[..5]);
}

#[test]
fn moving_inside_a_drive_leaves_what_was_taken_out() {
    let scene = Scene::new();
    let unwanted = Unwanted::default();
    for name in ["a.txt", "bare", "inner"] {
        unwanted.take_out(&path(name));
    }
    unwanted.put_back(&path("inner/deeper"));
    unwanted.put_back(&path("inner/d.txt"));
    let before = contents(&scene.from);
    let (ran, _) = scene.run(true, Some(&unwanted), &Control::new(), &Unattended);
    assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
    let (here, there) = (contents(&scene.from), contents(&scene.to));
    for (name, content) in before.iter().filter(|(_, content)| content.is_some()) {
        let moved = ["b.txt", "inner/deeper/e.txt", "inner/d.txt"].map(path).contains(name);
        assert_eq!(
            (there.get(name) == Some(content), here.get(name) == Some(content)),
            (moved, !moved),
            "{name:?}"
        );
    }
    assert!(scene.from.join("bare").is_dir() && !scene.to.join("bare").exists());
    assert!(!scene.from.join("inner/deeper").exists());
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn moving_to_another_drive_never_deletes_what_was_taken_out() {
    if env::var_os("FIU_LAB").is_none() {
        return;
    }
    for file_system in [FileSystem::Ntfs, FileSystem::ExFat] {
        let disk = VirtualDisk::create(file_system, 200).unwrap();
        let mut scene = Scene::new();
        scene.to = disk.root().unwrap().join("to");
        let unwanted = Unwanted::default();
        unwanted.take_out(&path("bare"));
        let before = contents(&scene.from);
        // It had already arrived when somebody took its folder out: it stays on both sides.
        let take = DoAt(Step::Published, |file: &Path| {
            if file.ends_with("c.txt") {
                assert!(unwanted.take_out(&path("inner")));
            }
        });
        let late = DoAt(Step::Leaving, |_: &Path| {
            assert!(!unwanted.take_out(&path("b.txt")), "it was already deleting");
        });
        let (ran, now) = scene.run(true, Some(&unwanted), &Control::new(), &Both(&take, &late));
        assert!(matches!(&ran, Ran::Finished(summary) if summary.is_complete()), "{ran:?}");
        let here = contents(&scene.from);
        for (name, content) in &before {
            let moved = ["a.txt", "b.txt"].map(path).contains(name);
            assert_eq!(here.get(name) == Some(content), !moved, "{name:?}");
        }
        assert_eq!(now.removed_files, 2);
        let there = contents(&scene.to);
        for name in ["a.txt", "b.txt", "inner/c.txt"].map(path) {
            assert!(there.get(&name) == before.get(&name), "{name:?}");
        }
        assert!(!scene.to.join("bare").exists());
    }
}

/// Somebody who cannot make up their mind, against a copy with several hands.
#[test]
fn changing_ones_mind_all_the_time_loses_nothing() {
    for round in 0..12_u32 {
        let folder = Folder::new();
        let (from, to) = (folder.join("from"), folder.join("to"));
        let mut names = Vec::new();
        for place in 0..6 {
            fs::create_dir_all(from.join(format!("{place}/deep"))).unwrap();
            for number in 0..12 {
                let deep = if number % 3 == 0 { "deep/" } else { "" };
                let name = path(&format!("{place}/{deep}{number}"));
                fs::write(from.join(&name), sample(3000 * number + place)).unwrap();
                names.push(name);
            }
        }
        let (unwanted, control, progress) =
            (Unwanted::default(), Control::new(), Progress::default());
        let is_over = AtomicBool::new(false);
        let summary = thread::scope(|scope| {
            scope.spawn(|| {
                let mut dice = round.wrapping_mul(0x9E37_79B9) | 1;
                // At some point everybody makes up their mind, or the copy would never end.
                for _ in 0..3000 {
                    if is_over.load(Ordering::Relaxed) {
                        break;
                    }
                    dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let pick = (dice >> 8) as usize;
                    let name = &names[pick % names.len()];
                    let target = match dice >> 30 {
                        0 => name.iter().next().map(Path::new).unwrap(),
                        1 => name.parent().unwrap(),
                        _ => name,
                    };
                    if pick & 0x1000 == 0 {
                        unwanted.take_out(target);
                    } else {
                        unwanted.put_back(target);
                    }
                    thread::yield_now();
                }
            });
            let request = Request {
                jobs: 4,
                unwanted: Some(&unwanted),
                judge: Some(&Nobody),
                ..Request::new(&from, &to, &control, &progress)
            };
            let summary = copy(&request);
            is_over.store(true, Ordering::Relaxed);
            summary
        });
        assert!(summary.is_complete(), "{summary:?}");
        for name in &names {
            let there = fs::read(to.join(name)).ok();
            // What was taken out after arriving stays, but what is wanted has to be there.
            assert!(there.is_some() || unwanted.is_out(name), "round {round}: {name:?} is missing");
            if let Some(there) = there {
                assert!(there == fs::read(from.join(name)).unwrap(), "{name:?}");
            }
        }
        let now = progress.look();
        assert_eq!((now.found_files, now.active.len()), (now.published_files, 0));
        assert_eq!(temporaries(folder.path()), [] as [PathBuf; 0]);
    }
}
