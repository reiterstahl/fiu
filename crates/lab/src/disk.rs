//! Virtual disks that can be filled, unplugged and given another letter without touching a real one.
//!
//! Every disk is a file inside a folder this module has just created. `diskpart` is only told to act
//! on that file, and letters are changed through the volume's own name, so there is no command here
//! that could land on another disk.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use std::{env, ptr, thread};
use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
use windows_sys::Win32::Storage::FileSystem::{
    DeleteVolumeMountPointW, GetLogicalDrives, GetVolumeInformationW,
    GetVolumeNameForVolumeMountPointW, GetVolumePathNamesForVolumeNameW, SetVolumeMountPointW,
};

/// Creating disks needs this variable set to 1, besides an elevated console.
pub const PERMISSION: &str = "FIU_LAB";

/// Windows takes a moment to notice that a disk came or went.
const PATIENCE: Duration = Duration::from_secs(30);

/// One disk operation at a time: they share the pool of free letters.
static TURN: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSystem {
    Ntfs,
    ExFat,
}

pub struct VirtualDisk {
    folder: PathBuf,
    image: PathBuf,
    /// `\\?\Volume{…}\`: the same whatever the letter is.
    volume: String,
    plugged: bool,
}

impl VirtualDisk {
    pub fn create(file_system: FileSystem, megabytes: u32) -> io::Result<Self> {
        if env::var(PERMISSION).as_deref() != Ok("1") {
            return Err(io::Error::other(format!("set {PERMISSION}=1 to allow virtual disks")));
        }
        let _turn = turn();
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = env::temp_dir().join(format!("fiu-lab-{}-{number}", std::process::id()));
        fs::create_dir(&folder)?;
        let mut disk = Self {
            image: folder.join("disk.vhdx"),
            folder,
            volume: String::new(),
            // From here on, dropping the disk cleans up whatever got created.
            plugged: true,
        };
        let letter = free_letter()?;
        let format = match file_system {
            FileSystem::Ntfs => "ntfs",
            FileSystem::ExFat => "exfat",
        };
        diskpart(
            &disk.folder,
            &format!(
                "create vdisk file=\"{}\" maximum={megabytes} type=expandable\n\
                 attach vdisk\n\
                 create partition primary\n\
                 format fs={format} label=FIULAB quick\n\
                 assign letter={letter}\n",
                disk.image.display()
            ),
        )?;
        disk.volume = wait_for("the new volume", || volume_at(letter).ok())?;
        Ok(disk)
    }

    /// The drive's root, such as `X:\`. It may change every time the disk is plugged in.
    pub fn root(&self) -> io::Result<PathBuf> {
        letter_of(&self.volume)?
            .map(|letter| PathBuf::from(format!("{letter}:\\")))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the disk has no letter"))
    }

    /// The identity that survives a change of letter.
    pub fn volume(&self) -> &str {
        &self.volume
    }

    /// Takes the disk away, even if there are files open on it.
    pub fn unplug(&mut self) -> io::Result<()> {
        let _turn = turn();
        self.detach()?;
        wait_for("the volume to go away", || (!is_present(&self.volume)).then_some(()))
    }

    pub fn plug(&mut self) -> io::Result<()> {
        let _turn = turn();
        diskpart(
            &self.folder,
            &format!("select vdisk file=\"{}\"\nattach vdisk\n", self.image.display()),
        )?;
        self.plugged = true;
        wait_for("the volume to come back", || is_present(&self.volume).then_some(()))?;
        // If somebody else has its old letter, Windows may leave it without one.
        if letter_of(&self.volume)?.is_none() {
            mount(&self.volume, free_letter()?)?;
        }
        Ok(())
    }

    pub fn set_letter(&self, letter: char) -> io::Result<()> {
        let _turn = turn();
        if let Some(current) = letter_of(&self.volume)? {
            let root = wide(&format!("{current}:\\"));
            // SAFETY: `root` is a null-terminated string that outlives the call.
            check(unsafe { DeleteVolumeMountPointW(root.as_ptr()) })?;
        }
        mount(&self.volume, letter)
    }

    /// Writes `name` until nothing else fits. Returns its size.
    pub fn fill(&self, name: &str) -> io::Result<u64> {
        let mut file = File::create_new(self.root()?.join(name))?;
        let chunk = vec![0xF1; 1 << 20];
        let mut written = 0;
        // Smaller and smaller pieces, down to one that a single sector could hold.
        for size in [1 << 20, 64 << 10, 4 << 10, 512] {
            loop {
                match file.write_all(&chunk[..size]).and_then(|()| file.sync_all()) {
                    Ok(()) => written += size as u64,
                    Err(e) if e.kind() == io::ErrorKind::StorageFull => break,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(written)
    }

    fn detach(&mut self) -> io::Result<()> {
        diskpart(
            &self.folder,
            &format!("select vdisk file=\"{}\"\ndetach vdisk\n", self.image.display()),
        )?;
        self.plugged = false;
        Ok(())
    }
}

impl Drop for VirtualDisk {
    fn drop(&mut self) {
        let _turn = turn();
        if self.plugged && self.image.exists() {
            let _ = self.detach();
        }
        if let Err(e) = fs::remove_dir_all(&self.folder) {
            eprintln!("could not clean up {}: {e}", self.folder.display());
        }
    }
}

fn turn() -> std::sync::MutexGuard<'static, ()> {
    // The lock guards no data, so a panic in another test leaves nothing to distrust.
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Runs a script. `diskpart` stops at the first command that fails.
fn diskpart(folder: &Path, script: &str) -> io::Result<()> {
    let path = folder.join("script.txt");
    fs::write(&path, script)?;
    let out = Command::new("diskpart").arg("/s").arg(&path).output()?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stdout);
    Err(io::Error::other(format!("diskpart failed ({}):\n{script}\n{said}", out.status)))
}

fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> io::Result<T> {
    let start = Instant::now();
    loop {
        if let Some(value) = ready() {
            return Ok(value);
        }
        if start.elapsed() > PATIENCE {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("waiting for {what}")));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

pub fn free_letter() -> io::Result<char> {
    // SAFETY: it takes no arguments.
    let used = unsafe { GetLogicalDrives() };
    if used == 0 {
        return Err(io::Error::last_os_error());
    }
    ('G'..='Z')
        .rev()
        .find(|&letter| used & (1 << (letter as u32 - 'A' as u32)) == 0)
        .ok_or_else(|| io::Error::other("no free drive letters"))
}

fn mount(volume: &str, letter: char) -> io::Result<()> {
    let root = wide(&format!("{letter}:\\"));
    let volume = wide(volume);
    // SAFETY: both are null-terminated strings that outlive the call.
    check(unsafe { SetVolumeMountPointW(root.as_ptr(), volume.as_ptr()) })
}

fn volume_at(letter: char) -> io::Result<String> {
    let root = wide(&format!("{letter}:\\"));
    let mut name = [0; 64];
    // SAFETY: `root` is null-terminated and the length passed is that of `name`.
    check(unsafe {
        GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
    })?;
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Ok(String::from_utf16_lossy(&name[..end]))
}

fn letter_of(volume: &str) -> io::Result<Option<char>> {
    let volume = wide(volume);
    let mut names = vec![0_u16; 256];
    loop {
        let mut needed = 0;
        // SAFETY: `volume` is null-terminated and the length passed is that of `names`.
        let result = check(unsafe {
            GetVolumePathNamesForVolumeNameW(
                volume.as_ptr(),
                names.as_mut_ptr(),
                names.len() as u32,
                &mut needed,
            )
        });
        match result {
            Err(e) if e.raw_os_error() == Some(ERROR_MORE_DATA as i32) => {
                names.resize(needed as usize, 0);
            }
            Err(e) => return Err(e),
            Ok(()) => break,
        }
    }
    let colon = u16::from(b':');
    Ok(names
        .split(|&c| c == 0)
        .find(|name| name.len() == 3 && name[1] == colon)
        .and_then(|name| char::from_u32(name[0].into())))
}

fn is_present(volume: &str) -> bool {
    let volume = wide(volume);
    // SAFETY: `volume` is null-terminated; every output is optional and declined.
    let found = unsafe {
        GetVolumeInformationW(
            volume.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
        )
    };
    found != 0
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
