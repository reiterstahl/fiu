//! A network folder that this same computer offers to itself.
//!
//! It goes through the whole of Windows' network file system, except for the cable. Only for
//! machines that get thrown away: while it exists, other computers on the network could see it.

use crate::disk::permission;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, id};
use std::sync::atomic::{AtomicU32, Ordering};

pub struct Share {
    name: String,
    folder: PathBuf,
}

impl Share {
    pub fn new(folder: &Path) -> io::Result<Self> {
        permission()?;
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("fiu-lab-{}-{}", id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let share = Self { name, folder: folder.to_owned() };
        share.open()?;
        Ok(share)
    }

    pub fn path(&self) -> PathBuf {
        format!(r"\\localhost\{}", self.name).into()
    }

    pub fn open(&self) -> io::Result<()> {
        // Only for whoever runs this. Besides, "everyone" has another name in each language.
        let person = std::env::var("USERNAME").map_err(io::Error::other)?;
        let folder = format!("{}={}", self.name, self.folder.display());
        net(&[&folder, &format!("/grant:{person},full")])
    }

    /// Like a server that goes away: whoever had files open loses them.
    pub fn close(&self) -> io::Result<()> {
        net(&[&self.name, "/delete", "/y"])
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        // It fails if it was already closed.
        let _ = self.close();
    }
}

fn net(args: &[&str]) -> io::Result<()> {
    let out = Command::new("net").arg("share").args(args).output()?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    Err(io::Error::other(format!("net share {args:?} failed: {said}")))
}
