//! Listens to the engine and tells the person what happened.

use crate::{Command, USAGE};
use fiu_core::checkpoint::Unattended;
use fiu_core::copy::{Outcome, Progress, Request, Verify, copy_file};
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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
    let line = StatusLine::new();
    let report = copy_file(&Request {
        source: Path::new(&command.source),
        destination: Path::new(&command.destination),
        verify: if command.compare { Verify::Blake3 } else { Verify::None },
        cancel: &CANCEL,
        progress: &|progress| line.show(progress),
        checkpoint: &Unattended,
    });
    line.clear();

    let code = match report.outcome {
        Outcome::Published { bytes, compared } => {
            let checked = if compared { "compared with the source" } else { "only size checked" };
            let seconds = start.elapsed().as_secs_f64();
            println!("Copied 1 file, {} ({bytes} bytes), {checked}, {seconds:.2} s", size(bytes));
            0
        }
        Outcome::Conflict { path } => {
            eprintln!("Not copied: {} already exists. It was left as it was.", shown(&path));
            1
        }
        Outcome::Cancelled => {
            eprintln!("Cancelled. Nothing was copied.");
            CANCELLED
        }
        Outcome::Rejected { path, reason } => {
            eprintln!("Not copied: {}: {reason}.", shown(&path));
            USAGE
        }
        Outcome::Failed { stage, path, error } => {
            eprintln!("Not copied: {}: failed while {stage}: {error}", shown(&path));
            1
        }
    };
    if let Some(left) = report.leftover {
        eprintln!("A temporary file could not be deleted: {}: {}", shown(&left.path), left.error);
    }
    ExitCode::from(code)
}

/// A line that rewrites itself, about five times a second, only if somebody is looking.
struct StatusLine {
    last: Mutex<Option<Instant>>,
    visible: bool,
}

impl StatusLine {
    const WIDTH: usize = 60;

    fn new() -> Self {
        Self { last: Mutex::new(None), visible: io::stderr().is_terminal() }
    }

    fn show(&self, progress: Progress) {
        if !self.visible {
            return;
        }
        let Ok(mut last) = self.last.lock() else { return };
        if last.is_some_and(|last| last.elapsed() < Duration::from_millis(200)) {
            return;
        }
        *last = Some(Instant::now());
        let text = match progress {
            Progress::Copying { done, total } => {
                format!("Copying: {} of {}", size(done), size(total))
            }
            Progress::Comparing { done, total } => {
                format!("Comparing: {} of {}", size(done), size(total))
            }
        };
        self.print(&text);
    }

    fn clear(&self) {
        if self.last.lock().is_ok_and(|last| last.is_some()) {
            self.print("");
        }
    }

    fn print(&self, text: &str) {
        // If the console is gone, the copy matters more than the line.
        let _ = write!(io::stderr(), "\r{text:<width$}\r", width = Self::WIDTH);
    }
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
