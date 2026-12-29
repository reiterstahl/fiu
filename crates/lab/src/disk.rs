//! Virtual disks that can be filled, unplugged and given another letter without touching a real one.
//!
//! Every disk is a file inside a folder this module has just created. `diskpart` formats it, always
//! in the same run that creates it, and letters are changed through the volume's own name, so there is
//! no command here that could land on another disk.
//!
//! The disk stays attached only while its handle is open: if a test dies, Windows unplugs it.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use std::{env, ptr, thread};
use windows_sys::Win32::Foundation::{ERROR_DIR_NOT_EMPTY, ERROR_MORE_DATA};
use windows_sys::Win32::Storage::FileSystem::{
    DeleteVolumeMountPointW, GetLogicalDrives, GetVolumeInformationW,
    GetVolumeNameForVolumeMountPointW, GetVolumePathNamesForVolumeNameW, SetVolumeMountPointW,
};
use windows_sys::Win32::Storage::Vhd::{
    ATTACH_VIRTUAL_DISK_FLAG_NONE, AttachVirtualDisk, DETACH_VIRTUAL_DISK_FLAG_NONE,
    DetachVirtualDisk, GetVirtualDiskPhysicalPath, OPEN_VIRTUAL_DISK_FLAG_NONE, OpenVirtualDisk,
    VIRTUAL_DISK_ACCESS_ATTACH_RW, VIRTUAL_DISK_ACCESS_DETACH, VIRTUAL_DISK_ACCESS_GET_INFO,
    VIRTUAL_STORAGE_TYPE, VIRTUAL_STORAGE_TYPE_DEVICE_VHDX, VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE};

/// Creating disks needs this variable set to 1, besides an elevated console.
pub const PERMISSION: &str = "FIU_LAB";

/// Windows takes a moment to notice that a disk came or went.
const PATIENCE: Duration = Duration::from_secs(30);

/// One disk operation at a time: they share the pool of free letters. It is for the threads of this
/// process, and for other processes there is a file.
static TURN: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSystem {
    Ntfs,
    ExFat,
    Fat32,
}

pub struct VirtualDisk {
    folder: PathBuf,
    image: PathBuf,
    /// `\\?\Volume{…}\`: the same whatever the letter is.
    volume: String,
    /// Open while the disk is plugged in.
    attached: Option<OwnedHandle>,
}

impl VirtualDisk {
    pub fn create(file_system: FileSystem, megabytes: u32) -> io::Result<Self> {
        permission()?;
        let _turn = turn();
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = env::temp_dir().join(format!("fiu-lab-{}-{number}", std::process::id()));
        fs::create_dir(&folder)?;
        let mut disk =
            Self { image: folder.join("disk.vhdx"), folder, volume: String::new(), attached: None };
        let letter = free_letter()?;
        let format = match file_system {
            FileSystem::Ntfs => "ntfs",
            FileSystem::ExFat => "exfat",
            FileSystem::Fat32 => "fat32",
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
        // `diskpart` leaves it attached for good. From here on it is tied to our handle.
        detach(&open(&disk.image)?)?;
        disk.wait_until_gone()?;
        disk.attach()?;
        Ok(disk)
    }

    /// The drive's root, such as `X:\`. It may change every time the disk is plugged in.
    ///
    /// Windows may still name the letter of a disk that is gone, so that alone is not enough.
    pub fn root(&self) -> io::Result<PathBuf> {
        if !is_present(&self.volume) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "the disk is unplugged"));
        }
        letter_of(&self.volume)?
            .map(|letter| PathBuf::from(format!("{letter}:\\")))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the disk has no letter"))
    }

    /// The drive below the file system, such as `\\.\PhysicalDrive2`. Reading it does not make Windows
    /// write down what it had only in its memory.
    pub fn below(&self) -> io::Result<PathBuf> {
        let disk = self.attached.as_ref().ok_or_else(|| io::Error::other("it is unplugged"))?;
        let mut path = [0_u16; 64];
        let mut size = size_of_val(&path) as u32;
        // SAFETY: the handle is open, and `size` is the one of `path` in bytes.
        win32(unsafe {
            GetVirtualDiskPhysicalPath(disk.as_raw_handle(), &mut size, path.as_mut_ptr())
        })?;
        let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
        Ok(OsString::from_wide(&path[..end]).into())
    }

    /// How many bytes were read from the drive itself since it was plugged in. What Windows answers
    /// from its memory does not count.
    pub fn bytes_read(&self) -> io::Result<u64> {
        // Asking for no access at all is enough to look at the counters.
        let drive = File::options().access_mode(0).open(self.below()?)?;
        let mut counters = DISK_PERFORMANCE::default();
        let mut returned = 0;
        // SAFETY: the pointer and the size describe `counters`, which outlives the call, and there is
        // no input.
        check(unsafe {
            DeviceIoControl(
                drive.as_raw_handle(),
                IOCTL_DISK_PERFORMANCE,
                ptr::null(),
                0,
                ptr::from_mut(&mut counters).cast(),
                size_of_val(&counters) as u32,
                &mut returned,
                ptr::null_mut(),
            )
        })?;
        Ok(counters.BytesRead.cast_unsigned())
    }

    /// The identity that survives a change of letter.
    pub fn volume(&self) -> &str {
        &self.volume
    }

    /// Takes the disk away, even if there are files open on it.
    pub fn unplug(&mut self) -> io::Result<()> {
        let _turn = turn();
        let handle = self.attached.take().ok_or_else(|| io::Error::other("already unplugged"))?;
        detach(&handle)?;
        self.wait_until_gone()
    }

    pub fn plug(&mut self) -> io::Result<()> {
        let _turn = turn();
        self.attach()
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

    fn attach(&mut self) -> io::Result<()> {
        let handle = open(&self.image)?;
        // SAFETY: the handle is open; every pointer is optional and declined.
        win32(unsafe {
            AttachVirtualDisk(
                handle.as_raw_handle(),
                ptr::null_mut(),
                ATTACH_VIRTUAL_DISK_FLAG_NONE,
                0,
                ptr::null(),
                ptr::null(),
            )
        })?;
        self.attached = Some(handle);
        wait_for("the volume to arrive", || is_present(&self.volume).then_some(()))?;
        // If somebody else has its old letter, Windows may leave it without one.
        if letter_of(&self.volume)?.is_none() {
            mount(&self.volume, free_letter()?)?;
        }
        Ok(())
    }

    fn wait_until_gone(&self) -> io::Result<()> {
        wait_for("the volume to go away", || (!is_present(&self.volume)).then_some(()))
    }
}

impl Drop for VirtualDisk {
    fn drop(&mut self) {
        let _turn = turn();
        // Still attached by `diskpart` if creating it failed halfway.
        if let Some(handle) = self.attached.take().or_else(|| open(&self.image).ok()) {
            let _ = detach(&handle);
        }
        // Windows lets go of the image a moment later.
        if let Err(e) = wait_for("the image", || fs::remove_dir_all(&self.folder).ok()) {
            eprintln!("could not clean up {}: {e}", self.folder.display());
        }
    }
}

pub(crate) fn permission() -> io::Result<()> {
    if env::var(PERMISSION).as_deref() == Ok("1") {
        return Ok(());
    }
    Err(io::Error::other(format!("set {PERMISSION}=1 to allow disks and shares")))
}

fn open(image: &Path) -> io::Result<OwnedHandle> {
    let kind = VIRTUAL_STORAGE_TYPE {
        DeviceId: VIRTUAL_STORAGE_TYPE_DEVICE_VHDX,
        VendorId: VIRTUAL_STORAGE_TYPE_VENDOR_MICROSOFT,
    };
    let path: Vec<u16> = image.as_os_str().encode_wide().chain([0]).collect();
    let mut handle = ptr::null_mut();
    // SAFETY: `kind` and the null-terminated `path` outlive the call, and `handle` is only read if it
    // succeeds.
    win32(unsafe {
        OpenVirtualDisk(
            &kind,
            path.as_ptr(),
            VIRTUAL_DISK_ACCESS_ATTACH_RW
                | VIRTUAL_DISK_ACCESS_DETACH
                | VIRTUAL_DISK_ACCESS_GET_INFO,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            ptr::null(),
            &mut handle,
        )
    })?;
    // SAFETY: the call succeeded, so this is an open handle that nobody else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn detach(disk: &OwnedHandle) -> io::Result<()> {
    // SAFETY: the handle is open.
    win32(unsafe { DetachVirtualDisk(disk.as_raw_handle(), DETACH_VIRTUAL_DISK_FLAG_NONE, 0) })
}

/// For the functions that return the error instead of saving it.
fn win32(code: u32) -> io::Result<()> {
    if code == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

/// Lets go of the file first, and it does so even if the process dies.
struct Turn {
    _among_processes: Option<File>,
    _among_threads: MutexGuard<'static, ()>,
}

fn turn() -> Turn {
    // The lock guards no data, so a panic in another test leaves nothing to distrust.
    let threads = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // Without it the tests still work, as long as nobody runs two at the same time.
    let file = File::create(env::temp_dir().join("fiu-lab.lock")).ok();
    let file = file.filter(|file| file.lock().is_ok());
    Turn { _among_processes: file, _among_threads: threads }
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

/// Windows frees the letter of a disk a moment after the disk is gone.
fn mount(volume: &str, letter: char) -> io::Result<()> {
    let root = wide(&format!("{letter}:\\"));
    let volume = wide(volume);
    let result = wait_for("the letter", || {
        // SAFETY: both are null-terminated strings that outlive the call.
        match check(unsafe { SetVolumeMountPointW(root.as_ptr(), volume.as_ptr()) }) {
            Err(e) if e.raw_os_error() == Some(ERROR_DIR_NOT_EMPTY as i32) => None,
            result => Some(result),
        }
    });
    result?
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
