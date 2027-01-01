//! Tells drives apart by what they are and not by the letter Windows gave them today.

use crate::win32;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, ErrorKind};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FindFirstVolumeW, FindNextVolumeW, FindVolumeClose,
    GetDiskFreeSpaceExW, GetDriveTypeW, GetFinalPathNameByHandleW, GetVolumeInformationW,
    GetVolumePathNamesForVolumeNameW, VOLUME_NAME_DOS, VOLUME_NAME_GUID,
};
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_EXTENT, DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE,
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
    StorageDeviceSeekPenaltyProperty,
};

/// How the name of every local volume starts. It goes on with an identifier that Windows remembers.
const VOLUME: &str = r"\\?\Volume{";

/// The one that `windows-sys` leaves out.
const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn text(wide: &[u16]) -> OsString {
    OsString::from_wide(wide.split(|&c| c == 0).next().unwrap_or_default())
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// The path of something that exists, with no links or aliases. On a local drive it starts with the
/// name of the volume, so it never leads to another drive that got the same letter.
pub fn real_path(path: &Path) -> io::Result<PathBuf> {
    let file =
        File::options().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
    // Network folders have no volume name, and neither do some emulated drives.
    path_of(&file, VOLUME_NAME_GUID).or_else(|_| path_of(&file, VOLUME_NAME_DOS))
}

fn path_of(file: &File, kind: u32) -> io::Result<PathBuf> {
    let mut buffer = vec![0_u16; 512];
    loop {
        // SAFETY: the handle is open and the length passed is that of `buffer`.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                kind,
            )
        } as usize;
        match length {
            0 => return Err(io::Error::last_os_error()),
            // When it does not fit, this is the length it needs.
            _ if length >= buffer.len() => buffer.resize(length + 1, 0),
            _ => return Ok(PathBuf::from(OsString::from_wide(&buffer[..length]))),
        }
    }
}

/// The start of a real path: `\\?\Volume{…}\` or `\\?\UNC\server\folder\`.
pub fn root(real: &Path) -> &Path {
    real.ancestors().last().unwrap_or(real)
}

/// Whether that root is a folder that some computer shares in the network.
pub fn is_shared(root: &Path) -> bool {
    root.as_os_str().as_encoded_bytes().starts_with(br"\\?\UNC\")
}

/// Sends to a drive every name that it still has pending, given a real path inside it.
///
/// On NTFS it is enough to flush the folder where each name is. exFAT says that it did it, but it only
/// writes the names down when what is flushed is a file or the root. A server decides on its own.
pub fn settle(real: &Path) -> io::Result<()> {
    let root = root(real);
    if is_shared(root) {
        return Ok(());
    }
    match win32::open_folder(root).and_then(|root| win32::flush_folder(&root)) {
        // Only a drive with permissions can say this, and those keep the names of each folder.
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => Ok(()),
        result => result,
    }
}

/// For Windows the root of a shared folder also ends in `\`, and without it, it says that the name is
/// wrong. When that folder is the whole path, nobody has put it.
fn wide_root(root: &Path) -> Vec<u16> {
    let mut root = root.as_os_str().to_owned();
    if !root.as_encoded_bytes().ends_with(b"\\") {
        root.push("\\");
    }
    wide(&root)
}

/// The path that a person would recognise: with a letter, and without the prefix for long paths.
pub fn friendly(real: &Path) -> PathBuf {
    let root = root(real);
    if root.as_os_str().as_encoded_bytes().starts_with(VOLUME.as_bytes()) {
        return match (mounted_at(root), real.strip_prefix(root)) {
            (Some(letter), Ok(rest)) if !rest.as_os_str().is_empty() => letter.join(rest),
            (Some(letter), _) => letter,
            _ => real.to_owned(),
        };
    }
    match real.to_str() {
        Some(text) => match (text.strip_prefix(r"\\?\UNC\"), text.strip_prefix(r"\\?\")) {
            (Some(share), _) => format!(r"\\{share}").into(),
            (None, Some(plain)) => plain.into(),
            _ => real.to_owned(),
        },
        None => real.to_owned(),
    }
}

/// The first letter or folder where a volume can be seen.
fn mounted_at(volume: &Path) -> Option<PathBuf> {
    let volume = wide(volume.as_os_str());
    let mut names = vec![0_u16; 1024];
    let mut needed = 0;
    // SAFETY: `volume` is null-terminated and the length passed is that of `names`.
    let found = check(unsafe {
        GetVolumePathNamesForVolumeNameW(
            volume.as_ptr(),
            names.as_mut_ptr(),
            names.len() as u32,
            &mut needed,
        )
    });
    let name = text(&names);
    (found.is_ok() && !name.is_empty()).then(|| name.into())
}

/// Whether the drive with that root is there now. Asking for its letter would not be enough: Windows
/// may keep naming the letter of a drive that is gone.
pub fn is_present(root: &Path) -> bool {
    information(root).is_ok()
}

/// The serial number, which changes when the drive is formatted, and the label.
fn information(root: &Path) -> io::Result<(u32, OsString)> {
    let root = wide_root(root);
    let (mut serial, mut label) = (0, [0_u16; 64]);
    let mut before = 0;
    // An empty card reader must give an error, not open a window asking for a card.
    // SAFETY: it only changes how this thread hears about errors, and it is put back below.
    unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut before) };
    // SAFETY: `root` is null-terminated, the length passed is that of `label`, and every output that
    // is null is optional.
    let found = check(unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            &mut serial,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
        )
    });
    // SAFETY: as above.
    unsafe { SetThreadErrorMode(before, ptr::null_mut()) };
    found.map(|()| (serial, text(&label)))
}

/// Whether the drive cannot hold a file of that size however empty it is. Windows only says that
/// there is no space.
pub fn is_too_big(root: &Path, size: u64) -> bool {
    let root = wide_root(root);
    let mut name = [0_u16; 32];
    // SAFETY: `root` is null-terminated, the length passed is that of `name`, and every output that
    // is null is optional.
    let found = check(unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    });
    // FAT and FAT32 write the size with 32 bits. exFAT is another thing.
    found.is_ok() && size > u64::from(u32::MAX) && text(&name).to_string_lossy().starts_with("FAT")
}

/// Whether a drive says that jumping from one file to another costs it nothing, as an SSD inside the
/// computer does. Any doubt counts as a no: one file at a time suits them all.
pub fn is_nimble(real: &Path) -> bool {
    const FIXED: u32 = 3;
    let root = root(real);
    let name = wide_root(root);
    // SAFETY: `name` is null-terminated.
    if unsafe { GetDriveTypeW(name.as_ptr()) } != FIXED {
        return false;
    }
    // Without its last `\` it is the drive itself, and not its first folder.
    let drive = OsString::from_wide(&name[..name.len() - 2]);
    let Ok(drive) = File::options().access_mode(0).open(drive) else { return false };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut answer = DEVICE_SEEK_PENALTY_DESCRIPTOR { Version: 0, Size: 0, IncursSeekPenalty: 1 };
    let mut length = 0;
    // SAFETY: the handle is open, and each length passed is that of the structure next to it.
    let found = check(unsafe {
        DeviceIoControl(
            drive.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of_val(&query) as u32,
            (&raw mut answer).cast(),
            size_of_val(&answer) as u32,
            &mut length,
            ptr::null_mut(),
        )
    });
    found.is_ok() && length as usize >= size_of_val(&answer) && answer.IncursSeekPenalty == 0
}

/// How many bytes a drive has read and written for anybody, counting only what it finished. Windows
/// keeps this number, so the drive is not bothered to know it. Network folders do not have it.
pub fn moved(root: &Path) -> io::Result<u64> {
    let name = wide_root(root);
    let drive = OsString::from_wide(&name[..name.len() - 2]);
    // Opened each time: nobody should have to wait for us to take the drive out.
    let drive = File::options().access_mode(0).open(drive)?;
    let mut counters = DISK_PERFORMANCE::default();
    let mut length = 0;
    // SAFETY: the handle is open, and the length passed is that of the structure next to it.
    check(unsafe {
        DeviceIoControl(
            drive.as_raw_handle(),
            IOCTL_DISK_PERFORMANCE,
            ptr::null(),
            0,
            (&raw mut counters).cast(),
            size_of_val(&counters) as u32,
            &mut length,
            ptr::null_mut(),
        )
    })?;
    Ok(counters.BytesRead.wrapping_add(counters.BytesWritten).cast_unsigned())
}

/// The disks where something is, however many letters they have: two copies at once to the same one
/// get in the way of each other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Disks {
    numbers: BTreeSet<u32>,
    /// Instead of them, for what is not in this computer or does not say.
    root: Option<PathBuf>,
}

impl Disks {
    pub fn of(real: &Path) -> Self {
        let root = root(real);
        match numbers(root) {
            Ok(numbers) if !numbers.is_empty() => Self { numbers, root: None },
            _ => Self { numbers: BTreeSet::new(), root: Some(root.to_owned()) },
        }
    }

    pub fn overlap(&self, other: &Self) -> bool {
        !self.numbers.is_disjoint(&other.numbers) || self.root.is_some() && self.root == other.root
    }
}

/// How Windows numbers the disks of a volume. Most have one.
fn numbers(root: &Path) -> io::Result<BTreeSet<u32>> {
    /// As Windows defines it, with room for as many as anybody has.
    #[repr(C)]
    struct Extents {
        count: u32,
        list: [DISK_EXTENT; 32],
    }
    let name = wide_root(root);
    let drive = OsString::from_wide(&name[..name.len() - 2]);
    let drive = File::options().access_mode(0).open(drive)?;
    let none = DISK_EXTENT { DiskNumber: 0, StartingOffset: 0, ExtentLength: 0 };
    let mut answer = Extents { count: 0, list: [none; 32] };
    let mut length = 0;
    // SAFETY: the handle is open, and the length passed is that of the structure next to it.
    check(unsafe {
        DeviceIoControl(
            drive.as_raw_handle(),
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            ptr::null(),
            0,
            (&raw mut answer).cast(),
            size_of_val(&answer) as u32,
            &mut length,
            ptr::null_mut(),
        )
    })?;
    Ok(answer.list.iter().take(answer.count as usize).map(|part| part.DiskNumber).collect())
}

fn capacity(root: &Path) -> io::Result<u64> {
    let root = wide_root(root);
    let mut total = 0;
    // SAFETY: `root` is null-terminated and the null outputs are optional.
    check(unsafe {
        GetDiskFreeSpaceExW(root.as_ptr(), ptr::null_mut(), &mut total, ptr::null_mut())
    })?;
    Ok(total)
}

/// Every local volume that Windows knows, plugged in or not.
fn all() -> io::Result<Vec<PathBuf>> {
    let mut name = [0_u16; 64];
    // SAFETY: the length passed is that of `name`.
    let search = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
    if search == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let mut found = Vec::new();
    let result = loop {
        found.push(PathBuf::from(text(&name)));
        // SAFETY: the search is open and the length passed is that of `name`.
        let next = unsafe { FindNextVolumeW(search, name.as_mut_ptr(), name.len() as u32) };
        match check(next) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    // SAFETY: the search is open and nobody uses it again.
    unsafe { FindVolumeClose(search) };
    result.map(|()| found)
}

/// What it takes to recognise a local drive when it comes back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// `\\?\Volume{…}\`. The same in this computer whatever the letter is.
    pub name: PathBuf,
    pub serial: u32,
    pub capacity: u64,
}

/// A path that can be found again even if its drive comes back with another letter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// `None` on the network.
    pub volume: Option<Volume>,
    /// Inside the volume, or the whole path if there is none.
    pub path: PathBuf,
    /// How a person would write it, when it was last seen.
    pub shown: PathBuf,
    /// The name somebody gave to the drive.
    pub label: OsString,
}

impl Place {
    /// The last part of the path is taken as it is: if it is a link, whoever uses it has to know.
    pub fn of(path: &Path) -> io::Result<Self> {
        let full = std::path::absolute(path)?;
        let real = match full.parent() {
            Some(folder) => {
                // The deepest folder that exists. The rest will be created.
                let found = folder.ancestors().find_map(|folder| match real_path(folder) {
                    Err(e) if e.kind() == ErrorKind::NotFound => None,
                    result => Some(result.map(|real| (real, folder))),
                });
                let (real, folder) = found.ok_or(ErrorKind::NotFound)??;
                real.join(full.strip_prefix(folder).map_err(io::Error::other)?)
            }
            None => real_path(&full)?,
        };
        let root = root(&real);
        let (serial, label) = information(root)?;
        let shown = friendly(&real);
        if !root.as_os_str().as_encoded_bytes().starts_with(VOLUME.as_bytes()) {
            return Ok(Self { volume: None, path: real, shown, label });
        }
        let volume = Volume { name: root.to_owned(), serial, capacity: capacity(root)? };
        let path = real.strip_prefix(root).map_err(io::Error::other)?.to_owned();
        Ok(Self { volume: Some(volume), path, shown, label })
    }

    /// Where it is now. `None` if its drive is not here, even if another one took its letter.
    pub fn find(&self) -> Option<PathBuf> {
        let Some(volume) = &self.volume else {
            return is_present(root(&self.path)).then(|| self.path.clone());
        };
        let is_it = |name: &PathBuf| information(name).is_ok_and(|(it, _)| it == volume.serial);
        if is_it(&volume.name) {
            return Some(volume.name.join(&self.path));
        }
        // Some USB drives get another name in another port. The serial number has only 32 bits, so
        // it has to be the only one of its size too.
        let mut same = all().ok()?.into_iter().filter(|name| {
            is_it(name) && capacity(name).is_ok_and(|total| total == volume.capacity)
        });
        match (same.next(), same.next()) {
            (Some(only), None) => Some(only.join(&self.path)),
            _ => None,
        }
    }

    /// Whether both mean the same path of the same drive.
    pub fn is(&self, other: &Self) -> bool {
        self.volume == other.volume && self.path == other.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs};

    #[test]
    fn a_place_is_found_again_and_reads_well() {
        let folder = env::temp_dir().join(format!("fiu-place-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        for name in ["here", "not/yet/there", ""] {
            let path = if name.is_empty() { folder.clone() } else { folder.join(name) };
            let place = Place::of(&path).unwrap();
            let found = place.find().unwrap();
            assert!(found.to_str().unwrap().starts_with(VOLUME), "{found:?}");
            assert!(!place.shown.to_str().unwrap().contains(r"\\?\"), "{place:?}");
            assert_eq!(friendly(&found), place.shown);
            assert!(place.is(&Place::of(&place.shown).unwrap()));
            fs::create_dir_all(&found).unwrap();
            assert!(path.is_dir());
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn another_drive_is_not_taken_for_it() {
        let mut place = Place::of(&env::temp_dir()).unwrap();
        place.volume.as_mut().unwrap().serial ^= 1;
        assert_eq!(place.find(), None);
    }

    #[test]
    fn a_drive_that_changed_its_name_is_recognised() {
        let mut place = Place::of(&env::temp_dir()).unwrap();
        let found = place.find();
        place.volume.as_mut().unwrap().name =
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\".into();
        assert_eq!(place.find(), found);
    }

    #[test]
    fn everything_in_one_drive_is_in_the_same_disk() {
        let real = real_path(&env::temp_dir()).unwrap();
        let disks = Disks::of(&real);
        assert!(!disks.numbers.is_empty() && disks.root.is_none(), "{disks:?}");
        assert!(disks.overlap(&Disks::of(root(&real))));
        let far = |path: &str| Disks::of(Path::new(path));
        let share = far(r"\\?\UNC\no.such.server\share\folder");
        assert!(!share.overlap(&disks) && !disks.overlap(&share));
        assert!(share.overlap(&far(r"\\?\UNC\no.such.server\share\other")));
        assert!(!share.overlap(&far(r"\\?\UNC\no.such.server\another\folder")));
    }

    #[test]
    fn network_and_plain_paths_read_well() {
        assert_eq!(
            friendly(Path::new(r"\\?\UNC\server\folder\file")),
            Path::new(r"\\server\folder\file")
        );
        assert_eq!(friendly(Path::new(r"\\?\C:\file")), Path::new(r"C:\file"));
        assert_eq!(
            root(Path::new(r"\\?\UNC\server\folder\a\b")),
            Path::new(r"\\?\UNC\server\folder\")
        );
    }
}
