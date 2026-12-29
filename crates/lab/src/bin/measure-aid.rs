//! What the measuring script needs and PowerShell does slowly or differently.
//!
//! `make <folder> <files> <MiB>`: the sample data. `plain <from> <to>`: the simplest copy possible, with
//! `std::fs::copy`, one file after another. `same <from> <to>`: whether both have the same content.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use std::{env, fs, io};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let paths: Vec<_> = args.iter().skip(1).map(Path::new).collect();
    let result = match (args.first().and_then(|a| a.to_str()), &paths[..]) {
        (Some("make"), [folder, small, big]) => {
            let number = |text: &Path| text.to_str().and_then(|text| text.parse().ok());
            match (number(small), number(big)) {
                (Some(small), Some(big)) => make(folder, small, big),
                _ => Err(io::Error::other("how many small files, and how big is the big one?")),
            }
        }
        (Some("plain"), [from, to]) => plain(from, to),
        (Some("same"), [from, to]) => same(from, to),
        _ => Err(io::Error::other(
            "make <folder> <files> <MiB>, plain <from> <to> or same <from> <to>",
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// One file of so many MiB, and `small` of 4 KiB, 100 in each folder. No two blocks are the same.
fn make(folder: &Path, small: usize, big: usize) -> io::Result<()> {
    let mut data = fiu_lab::random::sample((big << 20).max(small * 4096));
    fs::create_dir_all(folder.join("big"))?;
    fs::write(folder.join("big/file.bin"), &data[..big << 20])?;
    data.truncate(small * 4096);
    for (number, block) in data.as_chunks::<4096>().0.iter().enumerate() {
        let inner = folder.join("small").join((number / 100).to_string());
        fs::create_dir_all(&inner)?;
        fs::write(inner.join(format!("{number}.bin")), block)?;
    }
    Ok(())
}

fn plain(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            plain(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn same(from: &Path, to: &Path) -> io::Result<()> {
    let names = |folder: &Path| -> io::Result<Vec<_>> {
        let mut names: Vec<_> =
            fs::read_dir(folder)?.map(|e| Ok(e?.file_name())).collect::<io::Result<_>>()?;
        names.sort();
        Ok(names)
    };
    let expected = names(from)?;
    if expected != names(to)? {
        return Err(io::Error::other(format!("{} has other files", to.display())));
    }
    for name in expected {
        let (from, to) = (from.join(&name), to.join(&name));
        if from.is_dir() {
            same(&from, &to)?;
        } else if !is_equal(&from, &to)? {
            return Err(io::Error::other(format!("{} is different", to.display())));
        }
    }
    Ok(())
}

/// Without having both in memory.
fn is_equal(from: &Path, to: &Path) -> io::Result<bool> {
    let (mut from, mut to) = (File::open(from)?, File::open(to)?);
    if from.metadata()?.len() != to.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        let read = from.read(&mut a)?;
        if read == 0 {
            return Ok(true);
        }
        to.read_exact(&mut b[..read])?;
        if a[..read] != b[..read] {
            return Ok(false);
        }
    }
}
