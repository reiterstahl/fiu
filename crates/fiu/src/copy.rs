//! Listens to the engine and tells the person what happened.

use crate::{Command, USAGE};
use fiu_core::awake::Awake;
use fiu_core::checkpoint::Unattended;
use fiu_core::control::Control;
use fiu_core::copy::{Problem, Progress, Request, Side, Snapshot, Summary, Trouble, Verify, copy};
use fiu_core::journal::Order;
use fiu_core::operation::{Operation, Ran, Store, Wanted, is_running};
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};

pub const CANCELLED: u8 = 130;

pub static CONTROL: Control = Control::new();
/// The copy ended, and everything is written down.
pub static ENDED: AtomicBool = AtomicBool::new(false);

/// Runs on a thread that Windows creates for it.
unsafe extern "system" fn on_control(event: u32) -> i32 {
    CONTROL.postpone();
    if event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT {
        // The window is being closed or the computer is shutting down. Windows gives five seconds,
        // and ends the program as soon as this returns.
        let start = Instant::now();
        while !ENDED.load(Ordering::Relaxed) && start.elapsed() < Duration::from_millis(4500) {
            thread::sleep(Duration::from_millis(20));
        }
    }
    1
}

pub fn listen() {
    // SAFETY: the handler is a function that lives as long as the program and only touches atomics.
    if unsafe { SetConsoleCtrlHandler(Some(on_control), 1) } == 0 {
        eprintln!("Ctrl+C will not be able to clean up: {}", io::Error::last_os_error());
    }
}

pub fn run(command: &Command) -> ExitCode {
    listen();
    let source = Path::new(&command.source);
    let destination = Path::new(&command.destination);
    let verify = if command.compare { Verify::Blake3 } else { Verify::None };
    let operation = Store::of_this_person()
        .ok_or_else(|| io::Error::other("there is no folder for this person's data"))
        .and_then(|store| {
            let wanted = Wanted {
                source,
                destination,
                only: None,
                moves: command.moves,
                verify,
                jobs: command.jobs,
            };
            let mut operation = store.begin(&wanted)?;
            operation.lists(command.sums);
            Ok((store, operation))
        });
    let code = match operation {
        Ok((store, operation)) => {
            if operation.is_resumed() {
                println!("Picking up a copy that was left halfway.");
            }
            finish(&store, operation, command.strict)
        }
        Err(e) if is_running(&e) => {
            eprintln!("That copy is already running.");
            1
        }
        // Nothing is deleted without writing down what was done.
        Err(error) if command.moves => {
            eprintln!("Nothing was moved: {error}");
            1
        }
        // The list is part of what was asked for, and it needs to know what arrived in each run.
        Err(error) if command.sums => {
            eprintln!("Nothing was copied: {error}");
            1
        }
        // Without a journal it can be copied all the same. If the paths are wrong, the engine
        // explains it better.
        Err(error) => {
            let _awake = Awake::new();
            let start = Instant::now();
            let progress = Progress::default();
            let summary = watched(&progress, || {
                copy(&Request {
                    verify,
                    jobs: command.jobs,
                    ..Request::new(source, destination, &CONTROL, &progress)
                })
            });
            if summary.rejected.is_none() {
                eprintln!("This copy could not be written down to be picked up later: {error}");
            }
            tell(&summary, start.elapsed(), command.strict)
        }
    };
    ENDED.store(true, Ordering::Relaxed);
    ExitCode::from(code)
}

pub fn resume(id: Option<u64>, strict: bool) -> ExitCode {
    listen();
    let code = pick_up(id, strict).unwrap_or_else(|error| {
        eprintln!("{error}");
        1
    });
    ENDED.store(true, Ordering::Relaxed);
    ExitCode::from(code)
}

fn store() -> io::Result<Store> {
    Store::of_this_person().ok_or_else(|| io::Error::other("there are no unfinished copies"))
}

fn pick_up(id: Option<u64>, strict: bool) -> io::Result<u8> {
    let store = store()?;
    let unfinished = store.unfinished()?;
    let id = match (id, &unfinished[..]) {
        (Some(id), all) if all.iter().any(|one| one.id == id) => id,
        (Some(_), _) => return Err(io::Error::other("There is no unfinished copy with that id.")),
        (None, []) => {
            println!("There are no unfinished copies.");
            return Ok(0);
        }
        (None, [only]) => only.id,
        (None, all) => {
            println!("There are several. Choose one with: fiu resume <id>");
            for one in all {
                println!("  {:016x}  {}", one.id, route(&one.order));
            }
            return Ok(USAGE);
        }
    };
    match store.resume(id) {
        Ok(operation) => {
            println!("{}", route(operation.order()));
            Ok(finish(&store, operation, strict))
        }
        Err(e) if is_running(&e) => Err(io::Error::other("That copy is already running.")),
        Err(e) => Err(e),
    }
}

pub fn forget(id: u64) -> ExitCode {
    match store().and_then(|store| store.forget(id)) {
        Ok(()) => {
            println!("Forgotten. What it had copied stays.");
            ExitCode::SUCCESS
        }
        Err(e) if is_running(&e) => {
            eprintln!("That copy is running. Stop it first.");
            ExitCode::FAILURE
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            eprintln!("There is no unfinished copy with that id.");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn route(order: &Order) -> String {
    let how = if order.moves { "moving " } else { "" };
    format!("{how}{} -> {}", order.source.shown.display(), order.destination.shown.display())
}

/// Runs it to the end. If a drive goes away and somebody is looking, it waits for that same drive.
fn finish(store: &Store, operation: Operation, strict: bool) -> u8 {
    let (id, order) = (operation.id(), operation.order().clone());
    let mut operation = Some(operation);
    let mut code = 1;
    while let Some(now) = operation.take() {
        let start = Instant::now();
        let progress = Progress::default();
        let ran = watched(&progress, || now.run(&CONTROL, &progress, None, &Unattended));
        let side = match ran {
            Ran::Finished(summary) => {
                let code = tell(&summary, start.elapsed(), strict);
                if order.moves && !summary.renamed && summary.removed == 0 && code != 0 {
                    eprintln!("Not everything arrived, so no original was deleted.");
                }
                if order.sums && summary.renamed {
                    eprintln!("Nothing had to be read, so there is no list. To make it: fiu sums");
                }
                return code;
            }
            Ran::Halfway(summary, trouble) => {
                code = tell(&summary, start.elapsed(), strict);
                if let Some(error) = trouble {
                    eprintln!("Not everything could be written down for later: {error}");
                }
                if order.sums && summary.list.is_none() {
                    eprintln!("The list of sums is written once nothing is missing.");
                }
                if summary.silent.is_some() {
                    eprintln!("The drive stopped answering, and the copy stopped with it.");
                }
                match summary.lost {
                    Some(side) => side,
                    None => {
                        eprintln!("To go on: fiu resume {id:016x}");
                        return code;
                    }
                }
            }
            Ran::Missing(side) => side,
        };
        let place = if side == Side::Source { &order.source } else { &order.destination };
        eprintln!("The drive with {} is not here.", place.shown.display());
        if io::stderr().is_terminal() {
            eprintln!("Waiting for it. Ctrl+C leaves the rest for later.");
            while place.find().is_none() && !CONTROL.is_cancelled() {
                thread::sleep(Duration::from_millis(500));
            }
            if !CONTROL.is_cancelled() {
                match store.resume(id) {
                    Ok(again) => operation = Some(again),
                    Err(error) => eprintln!("It could not be picked up: {error}"),
                }
                continue;
            }
            code = CANCELLED;
        }
        eprintln!("To go on when it is back: fiu resume {id:016x}");
    }
    code
}

/// Explains the result and returns the exit code.
fn tell(summary: &Summary, time: Duration, strict: bool) -> u8 {
    if let Some((path, reason)) = &summary.rejected {
        eprintln!("Not copied: {}: {reason}.", path.display());
        return USAGE;
    }
    for problem in &summary.problems {
        let Problem { path, trouble, .. } = &**problem;
        let path = path.display();
        match trouble {
            Trouble::Exists => eprintln!("Left as it was: {path}: it already exists."),
            Trouble::Unsuitable(reason) => eprintln!("Not copied: {path}: {reason}."),
            Trouble::Failed { stage, error } => {
                eprintln!("Not copied: {path}: failed while {stage}: {error}");
            }
            Trouble::Stays(why) => eprintln!("Copied, but the original stays: {path}: {why}."),
            Trouble::Leftover(error) => {
                eprintln!("A temporary file could not be deleted: {path}: {error}");
            }
        }
    }
    let told = summary.problems.len() as u64;
    let untold = summary.conflicts + summary.errors - told;
    if untold > 0 {
        eprintln!("And {untold} more problems.");
    }
    for path in &summary.left_out {
        println!("Left out, because it belongs to Windows: {}", path.display());
    }
    if summary.conflicts > 0 || summary.errors > 0 {
        eprintln!("{} already existed. {} errors.", summary.conflicts, summary.errors);
    }
    let files = if summary.published == 1 { "file" } else { "files" };
    let checked = if summary.compared == summary.published && summary.published > 0 {
        "all verified"
    } else {
        "not verified"
    };
    let checked = if summary.published == 0 { "" } else { &format!(", {checked}") };
    let (bytes, seconds) = (size(summary.bytes), time.as_secs_f64());
    if summary.renamed {
        println!("Moved {} without leaving its drive, {seconds:.2} s", summary.published);
    } else {
        println!("Copied {} {files}, {bytes}{checked}, {seconds:.2} s", summary.published);
    }
    if summary.removed > 0 {
        println!("{} originals were deleted.", summary.removed);
    }
    if let Some(list) = &summary.list {
        println!("The sums are in {}", list.display());
    }
    if summary.unlisted > 0 {
        let unlisted = summary.unlisted;
        eprintln!("{unlisted} are not in the list: their names cannot be written in one.");
    }
    if summary.stripped > 0 {
        eprintln!(
            "{} arrived without additional data that they had: that drive cannot keep it.",
            summary.stripped
        );
    }
    if summary.confirmed > 0 {
        println!("{} were already there from before, and they match.", summary.confirmed);
    }
    if summary.cancelled {
        eprintln!("Cancelled. What was already copied stays.");
        return CANCELLED;
    }
    u8::from(!summary.is_complete() || strict && summary.stripped > 0)
}

/// Runs something while showing a line that rewrites itself five times a second, only if somebody is
/// looking.
fn watched<T>(progress: &Progress, work: impl FnOnce() -> T) -> T {
    watched_as(progress, line, work)
}

pub fn watched_as<T>(
    progress: &Progress,
    line: fn(&Snapshot) -> String,
    work: impl FnOnce() -> T,
) -> T {
    const WIDTH: usize = 78;
    if !io::stderr().is_terminal() {
        return work();
    }
    // If the console is gone, the copy matters more than the line.
    let print = |text: &str| drop(write!(io::stderr(), "\r{text:<WIDTH$.WIDTH$}\r"));
    thread::scope(|scope| {
        let (finished, wait) = channel::<()>();
        scope.spawn(move || {
            while wait.recv_timeout(Duration::from_millis(200)) == Err(RecvTimeoutError::Timeout) {
                print(&line(&progress.look()));
            }
            print("");
        });
        let result = work();
        drop(finished);
        result
    })
}

fn line(now: &Snapshot) -> String {
    // While files are still being found there is no honest percentage.
    let (files, bytes) = (now.found_files, size(now.found_bytes));
    let total = if now.all_found {
        format!("of {files} files, {bytes}")
    } else {
        format!("of {files} files found so far, {bytes}")
    };
    let done = now.published_files + now.confirmed_files;
    if now.silent {
        return format!("{done} {total}. The drive is not answering");
    }
    if now.settling {
        return format!("{done} {total}. Finishing writing to the drive");
    }
    if now.listing {
        return format!("{done} {total}. Writing the list. Read: {}", size(now.listed_bytes));
    }
    if now.leaving {
        let again = size(now.checked_again_bytes);
        return format!("Checking again: {again}. Originals deleted: {}", now.removed_files);
    }
    format!("{done} {total}. Written: {}", size(now.copied_bytes))
}

pub fn size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "KB")];
    match UNITS.iter().find(|(unit, _)| bytes >= *unit) {
        Some((unit, name)) => format!("{:.1} {name}", bytes as f64 / *unit as f64),
        None => format!("{bytes} bytes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_reports_lost_streams_without_changing_the_default() {
        let summary = Summary { published: 1, compared: 1, stripped: 1, ..Summary::default() };
        assert_eq!(tell(&summary, Duration::ZERO, false), 0);
        assert_eq!(tell(&summary, Duration::ZERO, true), 1);
        assert_eq!(tell(&Summary::default(), Duration::ZERO, true), 0);
    }
}
