//! Lists of sums: makes one, or checks a folder against it.

use crate::USAGE;
use crate::copy::{CANCELLED, CONTROL, ENDED, listen, size, watched_as};
use fiu_core::awake::Awake;
use fiu_core::copy::audit::{Findings, check, make, usual_list};
use fiu_core::copy::{Progress, Request, Snapshot};
use std::ffi::OsStr;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// How many names are told of what is not in the list. They are not a problem.
const TOLD: usize = 10;

/// `first` is the list when checking, and what it is about when making it.
pub fn audit(checks: bool, first: &OsStr, second: Option<&OsStr>, jobs: usize) -> ExitCode {
    listen();
    let _awake = Awake::new();
    let (first, second) = (Path::new(first), second.map(PathBuf::from));
    let progress = Progress::default();
    let code = if checks {
        // A name on its own is in the folder where we are.
        let folder = second.unwrap_or_else(|| match first.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => folder.to_owned(),
            _ => ".".into(),
        });
        check_all(&Request { jobs, ..Request::new(&folder, first, &CONTROL, &progress) })
    } else {
        let list = match second {
            Some(list) => Ok(list),
            None => usual_list(&Request::new(first, first, &CONTROL, &progress)),
        };
        list.and_then(|list| {
            make_it(&Request { jobs, ..Request::new(first, &list, &CONTROL, &progress) })
        })
    };
    ENDED.store(true, Ordering::Relaxed);
    ExitCode::from(code.unwrap_or_else(|error| {
        if CONTROL.is_cancelled() {
            return CANCELLED;
        }
        match error.kind() {
            ErrorKind::AlreadyExists => eprintln!("There is already something with that name."),
            _ => eprintln!("{}: {error}", first.display()),
        }
        USAGE
    }))
}

fn make_it(request: &Request) -> io::Result<u8> {
    let start = Instant::now();
    let made = watched_as(request.progress, line, || make(request))?;
    let code = tell(&made.findings);
    match &made.list {
        Some(list) => {
            let (files, bytes) = (made.findings.good, size(made.findings.bytes));
            let time = start.elapsed().as_secs_f64();
            println!("{files} files in the list, {bytes}, {time:.2} s");
            println!("{}", list.display());
        }
        None => eprintln!("No list was written."),
    }
    Ok(code)
}

fn check_all(request: &Request) -> io::Result<u8> {
    let start = Instant::now();
    let checked = watched_as(request.progress, line, || check(request))?;
    let code = tell(&checked.findings);
    let Findings { good, bytes, changed, missing, unknown, .. } = checked.findings;
    for path in checked.extra.iter().take(TOLD) {
        println!("Not in the list: {}", path.display());
    }
    let untold = checked.extras.saturating_sub(TOLD as u64);
    if untold > 0 {
        println!("And {untold} more that are not in the list.");
    }
    if !checked.strange.is_empty() {
        let (lines, first) = (checked.strange.len(), checked.strange[0]);
        eprintln!("{lines} lines of the list were not understood. The first one is {first}.");
    }
    let time = start.elapsed().as_secs_f64();
    println!("{good} files are as the list says, {}, {time:.2} s", size(bytes));
    if changed + missing + unknown > 0 {
        eprintln!("{changed} are not the same. {missing} are missing. {unknown} are not known.");
    }
    Ok(if code == 0 && !checked.is_fine() { 1 } else { code })
}

fn tell(findings: &Findings) -> u8 {
    for (path, wrong) in &findings.problems {
        eprintln!("{}: {wrong}.", path.display());
    }
    let all = findings.changed + findings.missing + findings.unknown;
    let untold = all - findings.problems.len() as u64;
    if untold > 0 {
        eprintln!("And {untold} more problems.");
    }
    if findings.cancelled {
        eprintln!("Stopped before the end.");
        return CANCELLED;
    }
    if findings.lost {
        eprintln!("The drive is not there or does not answer, and the rest was not read.");
    }
    u8::from(!findings.is_fine())
}

fn line(now: &Snapshot) -> String {
    if !now.all_found {
        return "Looking at what there is".into();
    }
    let (files, all) = (now.published_files, now.found_files);
    let (read, bytes) = (size(now.compared_bytes), size(now.found_bytes));
    let silent = if now.silent { ". The drive is not answering" } else { "" };
    format!("{files} of {all} files. Read: {read} of {bytes}{silent}")
}
