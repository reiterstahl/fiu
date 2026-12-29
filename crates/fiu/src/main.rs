use std::ffi::OsString;
use std::process::ExitCode;

#[cfg(windows)]
mod copy;

const HELP: &str = "\
Fiu, a file copier that cares about your files arriving whole.

Usage: fiu copy <source> <destination> [--jobs 1-32] [--verify blake3|none]

  <source>       The file or folder to copy.
  <destination>  The exact final path. The content of a folder goes directly inside it.
                 Missing folders are created. Files that already exist are left as they are.
  --jobs         How many files at once when copying a folder (default: 1).
  --verify       blake3 sends each copy to the drive, reads it back from there and compares it
                 with the source (default). none only compares sizes: it finishes sooner, and
                 Windows writes the files to the drive when it can.

  --help         Show this help
  --version      Show the version

Exit codes: 0 everything was copied, 1 something was not, because of an error or an
existing file, 2 invalid arguments or paths, 130 cancelled.";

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
        Some("copy") => match parse(&args[1..]) {
            Ok(command) => run(&command),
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

struct Command {
    source: OsString,
    destination: OsString,
    compare: bool,
    jobs: usize,
}

/// After `--`, everything is a path, even if it looks like an option.
fn parse(args: &[OsString]) -> Result<Command, String> {
    let mut paths = Vec::new();
    let mut compare = true;
    let mut jobs = 1;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--") => paths.extend(args.by_ref()),
            Some("--verify") => {
                compare = match args.next().and_then(|value| value.to_str()) {
                    Some("blake3") => true,
                    Some("none") => false,
                    _ => return Err("--verify needs blake3 or none".into()),
                }
            }
            Some("--jobs") => {
                jobs = args
                    .next()
                    .and_then(|value| value.to_str()?.parse().ok())
                    .filter(|jobs| (1..=32).contains(jobs))
                    .ok_or("--jobs needs a number from 1 to 32")?;
            }
            Some(option) if option.starts_with('-') => {
                return Err(format!("unknown option: {option}"));
            }
            _ => paths.push(arg),
        }
    }
    let [source, destination] = paths[..] else {
        return Err("copy needs a source and a destination".into());
    };
    Ok(Command { source: source.clone(), destination: destination.clone(), compare, jobs })
}

#[cfg(windows)]
fn run(command: &Command) -> ExitCode {
    copy::run(command)
}

#[cfg(not(windows))]
fn run(command: &Command) -> ExitCode {
    let Command { source, destination, compare, jobs } = command;
    eprintln!(
        "Fiu only copies on Windows for now ({source:?}, {destination:?}, {compare}, {jobs})"
    );
    ExitCode::FAILURE
}
