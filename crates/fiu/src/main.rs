use std::ffi::OsString;
use std::process::ExitCode;

#[cfg(windows)]
mod copy;

const HELP: &str = "\
Fiu, a file copier that cares about your files arriving whole.

Usage: fiu copy <source> <destination> [--verify blake3|none]

  <source>       The file to copy. Folders are not supported yet.
  <destination>  The exact final path, with the file's name. Missing folders are created.
                 If something already has that name, it is left as it is.
  --verify       blake3 reads both files again and compares them (default).
                 none only compares their sizes.

  --help         Show this help
  --version      Show the version

Exit codes: 0 copied, 1 not copied because of an error or an existing file,
2 invalid arguments or paths, 130 cancelled.";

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
}

/// After `--`, everything is a path, even if it looks like an option.
fn parse(args: &[OsString]) -> Result<Command, String> {
    let mut paths = Vec::new();
    let mut compare = true;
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
            Some(option) if option.starts_with('-') => {
                return Err(format!("unknown option: {option}"));
            }
            _ => paths.push(arg),
        }
    }
    let [source, destination] = paths[..] else {
        return Err("copy needs a source and a destination".into());
    };
    Ok(Command { source: source.clone(), destination: destination.clone(), compare })
}

#[cfg(windows)]
fn run(command: &Command) -> ExitCode {
    copy::run(command)
}

#[cfg(not(windows))]
fn run(command: &Command) -> ExitCode {
    let Command { source, destination, compare } = command;
    eprintln!("Fiu only copies on Windows for now ({source:?}, {destination:?}, {compare})");
    ExitCode::FAILURE
}
