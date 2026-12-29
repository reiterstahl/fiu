use std::process::ExitCode;

const HELP: &str = "\
Fiu, a file copier that cares about your files arriving whole.

This is a foundation build: it cannot copy anything yet.

Usage: fiu [--help | --version]";

/// Invalid arguments.
const USAGE: u8 = 2;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [arg] if arg == "--version" || arg == "-V" => println!("fiu {}", env!("CARGO_PKG_VERSION")),
        [arg] if arg == "--help" || arg == "-h" => println!("{HELP}"),
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(USAGE);
        }
    }
    ExitCode::SUCCESS
}
