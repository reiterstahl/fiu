use std::ffi::{OsStr, OsString};
use std::process::ExitCode;

#[cfg(windows)]
mod audit;
#[cfg(windows)]
mod copy;

const HELP: &str = "\
Fiu, a file copier that cares about your files arriving whole.

Usage: fiu copy <source> <destination> [--jobs 1-32] [--verify blake3|none] [--sums] [--strict]
       fiu move <source> <destination> [--jobs 1-32] [--sums] [--strict]
       fiu resume [<id>] [--strict]
       fiu forget <id>
       fiu sums <folder> [<list>] [--jobs 1-32]
       fiu check <list> [<folder>] [--jobs 1-32]

  <source>       The file or folder to copy.
  <destination>  The exact final path. The content of a folder goes directly inside it.
                 Missing folders are created. Files that already exist are left as they are.
  --jobs         How many files at once when copying a folder (default: 1).
  --verify       blake3 sends each copy to the drive, reads it back from there and compares it
                 with the source (default). none only compares sizes: it finishes sooner, and
                 Windows writes the files to the drive when it can.
  --sums         Once nothing is missing, leave at the destination a list with the SHA-256 sum
                 of every file that arrived. It is the one that check reads.

  --strict       Return 1 if any file lost additional data reported by Fiu. Applies to this
                 invocation only. Use it again when resuming.

  move           The same, and then the originals are deleted. Inside one drive only the names
                 change. Between two, everything is verified, and nothing is deleted until
                 every file has arrived.
  resume         Picks up a copy that was left halfway: cancelled, with errors or cut short. The
                 same copy command does it too. With several, it lists them with their id.
  forget         Drops one from that list. What it had copied stays.

  sums           Reads a file, or everything in a folder, and writes the SHA-256 sum of each file
                 in a list that other programs read too. Without a name, the list stays in the
                 folder itself, or next to the file.
  check          Reads the files of a list and tells which are missing or not the same. Without a
                 folder, it is the one where the list is. Nothing is changed.

  --help         Show this help
  --version      Show the version

Exit codes: 0 everything was copied, 1 something was not, because of an error or an
existing file, 2 invalid arguments or paths, 130 cancelled. For sums and check, 1 is that
some file is missing, is not the same or could not be read.";

/// Invalid arguments or paths.
const USAGE: u8 = 2;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|arg| arg.to_str()) {
        Some("--version" | "-V") if args.len() == 1 => {
            println!("fiu {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") if args.len() == 1 => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Some(verb @ ("copy" | "move")) => match parse(&args[1..]) {
            Ok(Command { compare: false, .. }) if verb == "move" => {
                usage("a move is always verified")
            }
            Ok(command) => run(&Command { moves: verb == "move", ..command }),
            Err(problem) => usage(&problem),
        },
        Some("resume") => {
            let (args, strict) = match &args[1..] {
                [rest @ .., flag] if flag == "--strict" => (rest, true),
                rest => (rest, false),
            };
            match args {
                [] => resume(None, strict),
                [id] => match id_of(id) {
                    Some(id) => resume(Some(id), strict),
                    None => usage("that is not the id of a copy"),
                },
                _ => usage("expected resume [<id>] [--strict]"),
            }
        }
        Some("forget") => match args.get(1).and_then(|id| id_of(id)) {
            Some(id) if args.len() == 2 => forget(id),
            _ => usage("forget needs the id of a copy"),
        },
        Some(verb @ ("sums" | "check")) => match parse_audit(&args[1..]) {
            Ok((first, second, jobs)) => audit(verb == "check", first, second, jobs),
            Err(problem) => usage(&problem),
        },
        Some(other) => usage(&format!("unknown command: {other}")),
        None => usage("nothing to do"),
    }
}

fn usage(problem: &str) -> ExitCode {
    eprintln!("{problem}\n\n{HELP}");
    ExitCode::from(USAGE)
}

/// The number that names an unfinished copy.
fn id_of(text: &OsStr) -> Option<u64> {
    text.to_str().and_then(|text| u64::from_str_radix(text, 16).ok())
}

struct Command {
    source: OsString,
    destination: OsString,
    compare: bool,
    jobs: usize,
    moves: bool,
    strict: bool,
    sums: bool,
}

/// After `--`, everything is a path, even if it looks like an option.
fn parse(args: &[OsString]) -> Result<Command, String> {
    let mut paths = Vec::new();
    let mut compare = true;
    let mut jobs = 1;
    let mut strict = false;
    let mut sums = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--") => paths.extend(args.by_ref()),
            Some("--strict") => strict = true,
            Some("--sums") => sums = true,
            Some("--verify") => {
                compare = match args.next().and_then(|value| value.to_str()) {
                    Some("blake3") => true,
                    Some("none") => false,
                    _ => return Err("--verify needs blake3 or none".into()),
                }
            }
            Some("--jobs") => {
                jobs = jobs_of(args.next())?;
            }
            Some(option) if option.starts_with('-') => {
                return Err(format!("unknown option: {option}"));
            }
            _ => paths.push(arg),
        }
    }
    let [source, destination] = paths[..] else {
        return Err("it needs a source and a destination".into());
    };
    if sums && !compare {
        return Err("--sums needs the copy to be verified".into());
    }
    Ok(Command {
        source: source.clone(),
        destination: destination.clone(),
        compare,
        jobs,
        moves: false,
        strict,
        sums,
    })
}

fn jobs_of(value: Option<&OsString>) -> Result<usize, String> {
    value
        .and_then(|value| value.to_str()?.parse().ok())
        .filter(|jobs| (1..=32).contains(jobs))
        .ok_or_else(|| "--jobs needs a number from 1 to 32".into())
}

/// One path, perhaps another one, and how many files at once.
fn parse_audit(args: &[OsString]) -> Result<(&OsStr, Option<&OsStr>, usize), String> {
    let mut paths = Vec::new();
    let mut jobs = 1;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--") => paths.extend(args.by_ref()),
            Some("--jobs") => jobs = jobs_of(args.next())?,
            Some(option) if option.starts_with('-') => {
                return Err(format!("unknown option: {option}"));
            }
            _ => paths.push(arg),
        }
    }
    match paths[..] {
        [first] => Ok((first, None, jobs)),
        [first, second] => Ok((first, Some(second), jobs)),
        _ => Err("it needs one path, or two".into()),
    }
}

#[cfg(windows)]
use audit::audit;
#[cfg(windows)]
use copy::{forget, resume, run};

#[cfg(not(windows))]
fn audit(_: bool, _: &OsStr, _: Option<&OsStr>, _: usize) -> ExitCode {
    resume(None, false)
}

#[cfg(not(windows))]
fn run(command: &Command) -> ExitCode {
    let Command { source, destination, compare, jobs, moves, strict, sums } = command;
    eprintln!(
        "Fiu needs Windows ({source:?}, {destination:?}, {compare}, {jobs}, {moves}, {strict}, {sums})"
    );
    ExitCode::FAILURE
}

#[cfg(not(windows))]
fn resume(_: Option<u64>, _: bool) -> ExitCode {
    eprintln!("Fiu only copies on Windows for now");
    ExitCode::FAILURE
}

#[cfg(not(windows))]
fn forget(_: u64) -> ExitCode {
    resume(None, false)
}
