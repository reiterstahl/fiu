//! Copies and moves for as long as somebody wants, interrupting everything at random. It says the
//! seed of each round: `FIU_SEED` begins there again, although the moments are never exactly the same.
//!
//! `FIU_SOAK` is for how many minutes. Without it, it is only a taste.
#![cfg(windows)]

use fiu_core::checkpoint::Unattended;
use fiu_core::control::Control;
use fiu_core::copy::{Progress, Summary, Verify};
use fiu_core::operation::{Ran, Store, Wanted};
use fiu_lab::disk::{FileSystem, VirtualDisk};
use fiu_lab::folder::{Folder, contents, sample, temporaries};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, thread};

const WHY: &str = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored";

/// How many times a drive goes away in one run. The desktop of Windows keeps something of each drive
/// that comes: after a thousand or so it takes 3 GB, and then it closes.
const UNPLUGGED: usize = 400;

/// SplitMix64: what matters is that a seed always gives the same round.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % sides
    }

    fn yes(&mut self) -> bool {
        self.roll(2) == 0
    }

    fn size(&mut self) -> usize {
        let limit = match self.roll(20) {
            0 => 1,
            1..=11 => 60_000,
            12..=15 => 1_200_000,
            16..=18 => 6_000_000,
            _ => 40_000_000,
        };
        self.roll(limit) as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Cut {
    Postpone,
    Stop,
    Kill,
    Unplug,
}

struct Round {
    state: PathBuf,
    from: PathBuf,
    to: PathBuf,
    all: BTreeMap<PathBuf, Option<Vec<u8>>>,
    moves: bool,
    verify: Verify,
    jobs: usize,
}

fn plant(from: &Path, dice: &mut Dice) {
    let mut folders = vec![from.to_owned()];
    for number in 0..dice.roll(6) {
        let inside = &folders[dice.roll(folders.len() as u64) as usize];
        folders.push(inside.join(format!("folder {number}")));
    }
    for folder in &folders {
        fs::create_dir_all(folder).unwrap();
    }
    for number in 0..5 + dice.roll(40) {
        let folder = &folders[dice.roll(folders.len() as u64) as usize];
        fs::write(folder.join(format!("file {number}.bin")), sample(dice.size())).unwrap();
    }
    // Sometimes enough big ones for them to wait for their turn.
    if dice.roll(8) == 0 {
        for number in 0..4 + dice.roll(6) {
            let size = (16 << 20) + dice.roll(16 << 20) as usize;
            fs::write(from.join(format!("big {number}.bin")), sample(size)).unwrap();
        }
    }
}

impl Round {
    fn store(&self) -> Store {
        Store::at(self.state.clone())
    }

    fn run(&self, control: &Control) -> Ran {
        let wanted = Wanted {
            source: &self.from,
            destination: &self.to,
            only: None,
            moves: self.moves,
            verify: self.verify,
            jobs: self.jobs,
        };
        let operation = self.store().begin(&wanted).unwrap();
        operation.run(control, &Progress::default(), None, &Unattended)
    }

    /// Runs it until that moment. Whether it got to the end before.
    fn cut(&self, cut: Cut, after: Duration, disk: &mut VirtualDisk) -> bool {
        if cut == Cut::Kill {
            // It leaves the order written, for the other process.
            let stopped = Control::new();
            stopped.postpone();
            if matches!(self.run(&stopped), Ran::Finished(_)) {
                return true;
            }
            let mut child = Command::new(env::current_exe().unwrap())
                .args(["--exact", "child"])
                .env("FIU_SOAK_STATE", &self.state)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            // Starting takes a while too.
            thread::sleep(after + Duration::from_millis(30));
            let _ = child.kill();
            child.wait().unwrap();
            return self.store().unfinished().unwrap().is_empty();
        }
        let control = Control::new();
        thread::scope(|scope| {
            let running = scope.spawn(|| self.run(&control));
            thread::sleep(after);
            match cut {
                Cut::Postpone => control.postpone(),
                Cut::Stop => control.cancel(),
                _ => {
                    let root = disk.root().unwrap();
                    disk.unplug().unwrap();
                    let ran = running.join().unwrap();
                    disk.plug().unwrap();
                    assert_eq!(disk.root().unwrap(), root, "the test needs the same letter");
                    return matches!(ran, Ran::Finished(_));
                }
            }
            matches!(running.join().unwrap(), Ran::Finished(_))
        })
    }

    /// Wherever it was cut: no original is lost, and no copy has its name before being whole.
    fn assert_nothing_lost(&self) {
        for (name, content) in self.all.iter().filter(|(_, content)| content.is_some()) {
            let [from, to] = [&self.from, &self.to].map(|side| fs::read(side.join(name)).ok());
            assert!(to.is_none() || to == *content, "{} is halfway", name.display());
            assert!(from.is_none() || from == *content, "{} is damaged", name.display());
            assert!(from.is_some() || self.moves && to.is_some(), "{} is lost", name.display());
        }
    }

    fn assert_done(&self) {
        assert!(contents(&self.to) == self.all, "{:?}", contents(&self.to).keys());
        if self.moves {
            assert!(!self.from.exists(), "{:?}", contents(&self.from).keys());
        } else {
            assert!(contents(&self.from) == self.all);
        }
        for folder in self.all.iter().filter(|(_, content)| content.is_none()) {
            assert!(temporaries(&self.to.join(folder.0)).is_empty());
        }
        assert!(temporaries(&self.to).is_empty());
        assert!(self.store().unfinished().unwrap().is_empty());
    }
}

#[test]
fn child() {
    let Some(state) = env::var_os("FIU_SOAK_STATE") else { return };
    let store = Store::at(state.into());
    let id = store.unfinished().unwrap()[0].id;
    let operation = store.resume(id).unwrap();
    operation.run(&Control::new(), &Progress::default(), None, &Unattended);
}

fn is_good(summary: &Summary, moves: bool) -> bool {
    summary.is_complete() || moves && summary.errors == 0 && summary.conflicts == 0
}

#[test]
#[ignore = "creates virtual disks: FIU_LAB=1, elevated, -- --ignored"]
fn whatever_happens_nothing_is_lost() {
    let minutes = env::var("FIU_SOAK").ok().and_then(|it| it.parse::<f64>().ok()).unwrap_or(0.7);
    let first = env::var("FIU_SEED").ok().and_then(|it| it.parse::<u64>().ok());
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let mut seed = first.unwrap_or(now * 1000);
    let mut disks = [FileSystem::Ntfs, FileSystem::ExFat]
        .map(|file_system| (file_system, VirtualDisk::create(file_system, 1500).expect(WHY)));
    let begun = Instant::now();
    let mut tally = BTreeMap::new();
    let (mut rounds, mut files, mut bytes) = (0, 0, 0);
    while begun.elapsed().as_secs_f64() < minutes * 60.0 {
        let mut dice = Dice(seed);
        let (file_system, disk) = &mut disks[dice.roll(2) as usize];
        let folder = Folder::new();
        let there = disk.root().unwrap().join("round");
        let here = folder.join("round");
        let (from, to) = if dice.yes() { (here, there) } else { (there, here) };
        plant(&from, &mut dice);
        let moves = dice.yes();
        let verify = if moves || dice.roll(4) > 0 { Verify::Blake3 } else { Verify::None };
        let jobs = 1 + dice.roll(8) as usize;
        let all = contents(&from);
        let round = Round { state: folder.join("state"), from, to, all, moves, verify, jobs };
        let mut story = format!("seed {seed}: {file_system:?}, moves {moves}, {verify:?}, {jobs}:");
        println!("{story}");
        let count = round.all.values().flatten().count();
        let size = round.all.values().flatten().map(Vec::len).sum::<usize>();
        // About how long it takes, so that most of them come in the middle.
        let whole = 60 + (size / 400_000 + count * 5 / jobs.min(count)) as u64;
        // If something goes wrong, what is on the screen is how to repeat it.
        for _ in 0..1 + dice.roll(10) {
            let cut = match dice.roll(10) {
                0..=2 => Cut::Postpone,
                3..=4 => Cut::Stop,
                5..=7 => Cut::Kill,
                // Without checking, what was in the memory of Windows goes away with the drive.
                _ if verify == Verify::None => Cut::Kill,
                _ if tally.get(&Cut::Unplug).is_some_and(|&times| times >= UNPLUGGED) => Cut::Kill,
                _ => Cut::Unplug,
            };
            let after = Duration::from_millis(dice.roll(whole));
            story += &format!(" {cut:?} {}", after.as_millis());
            println!("  {cut:?} after {} ms", after.as_millis());
            let is_over = round.cut(cut, after, disk);
            round.assert_nothing_lost();
            if is_over {
                break;
            }
            *tally.entry(cut).or_insert(0) += 1;
        }
        if !round.store().unfinished().unwrap().is_empty() || !round.to.exists() {
            let ran = round.run(&Control::new());
            let Ran::Finished(summary) = ran else { panic!("{story}: {ran:?}") };
            assert!(is_good(&summary, moves), "{story}: {summary:?}");
        }
        round.assert_done();
        rounds += 1;
        files += count;
        bytes += size;
        for side in [&round.from, &round.to] {
            let _ = fs::remove_dir_all(side);
        }
        seed += 1;
    }
    println!("{rounds} rounds, {files} files, {} MB, {tally:?}", bytes / 1_000_000);
    assert!(rounds > 0);
}
