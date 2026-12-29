//! Listens to the engine and tells the person what happened.

use crate::{Command, USAGE};
use fiu_core::checkpoint::Unattended;
use fiu_core::copy::{Problem, Progress, Request, Snapshot, Summary, Trouble, Verify, copy};
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};

const CANCELLED: u8 = 130;

static CANCEL: AtomicBool = AtomicBool::new(false);

/// Runs on a thread that Windows creates for it.
unsafe extern "system" fn on_control(event: u32) -> i32 {
    if event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT {
        CANCEL.store(true, Ordering::Relaxed);
        return 1;
    }
    0
}

pub fn run(command: &Command) -> ExitCode {
    // SAFETY: the handler is a function that lives as long as the program and only touches an atomic.
    if unsafe { SetConsoleCtrlHandler(Some(on_control), 1) } == 0 {
        eprintln!("Ctrl+C will not be able to clean up: {}", io::Error::last_os_error());
    }
    let start = Instant::now();
    let progress = Progress::default();
    let summary = watched(&progress, || {
        copy(&Request {
            source: Path::new(&command.source),
            destination: Path::new(&command.destination),
            verify: if command.compare { Verify::Blake3 } else { Verify::None },
            jobs: command.jobs,
            cancel: &CANCEL,
            progress: &progress,
            checkpoint: &Unattended,
        })
    });
    ExitCode::from(tell(&summary, start.elapsed()))
}

/// Explains the result and returns the exit code.
fn tell(summary: &Summary, time: Duration) -> u8 {
    if let Some((path, reason)) = &summary.rejected {
        eprintln!("Not copied: {}: {reason}.", shown(path));
        return USAGE;
    }
    for Problem { path, trouble } in &summary.problems {
        let path = shown(path);
        match trouble {
            Trouble::Exists => eprintln!("Left as it was: {path}: it already exists."),
            Trouble::Unsuitable(reason) => eprintln!("Not copied: {path}: {reason}."),
            Trouble::Failed { stage, error } => {
                eprintln!("Not copied: {path}: failed while {stage}: {error}");
            }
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
        println!("Left out, because it belongs to Windows: {}", shown(path));
    }
    if summary.conflicts > 0 || summary.errors > 0 {
        eprintln!("{} already existed. {} errors.", summary.conflicts, summary.errors);
    }
    let files = if summary.published == 1 { "file" } else { "files" };
    // Not "verified": this second read may come from memory and not from the drive.
    let checked = if summary.compared == summary.published && summary.published > 0 {
        "compared with the source"
    } else {
        "only sizes checked"
    };
    let checked = if summary.published == 0 { "" } else { &format!(", {checked}") };
    let (bytes, seconds) = (size(summary.bytes), time.as_secs_f64());
    println!("Copied {} {files}, {bytes}{checked}, {seconds:.2} s", summary.published);
    if summary.cancelled {
        eprintln!("Cancelled. What was already copied stays.");
        return CANCELLED;
    }
    u8::from(!summary.is_complete())
}

/// Runs something while showing a line that rewrites itself five times a second, only if somebody is
/// looking.
fn watched<T>(progress: &Progress, work: impl FnOnce() -> T) -> T {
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
    format!("{} {total}. Written: {}", now.published_files, size(now.copied_bytes))
}

fn size(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "KB")];
    match UNITS.iter().find(|(unit, _)| bytes >= *unit) {
        Some((unit, name)) => format!("{:.1} {name}", bytes as f64 / *unit as f64),
        None => format!("{bytes} bytes"),
    }
}

/// Without the prefix that Windows needs for long paths and nobody wants to read.
fn shown(path: &Path) -> String {
    let text = path.display().to_string();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    text.strip_prefix(r"\\?\").map_or(text.clone(), str::to_owned)
}
