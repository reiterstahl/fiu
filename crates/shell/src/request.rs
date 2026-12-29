//! What to copy, whether Fiu may take care of it, and how Fiu finds out.

use std::ffi::{OsStr, OsString, c_void};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::{env, thread};
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, HMODULE};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Storage::FileSystem::GetVolumePathNameW;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{
    CreateProcessW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    FO_COPY, FO_MOVE, FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR, SHFILEOPSTRUCTW, SHFileOperationW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

static MODULE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

pub fn remember(module: HINSTANCE) {
    MODULE.store(module.0, Ordering::Relaxed);
}

/// Fiu, which is installed next to this library. In the tests, whatever is running.
pub fn program() -> Option<PathBuf> {
    if cfg!(test) {
        return env::current_exe().ok();
    }
    let module = HMODULE(MODULE.load(Ordering::Relaxed));
    let mut path = vec![0_u16; 32768];
    // SAFETY: the module is this one, and the slice knows its length.
    let length = unsafe { GetModuleFileNameW(Some(module), &mut path) } as usize;
    let library = PathBuf::from(OsString::from_wide(path.get(..length)?));
    Some(library.with_file_name("fiuw.exe")).filter(|program| program.is_file())
}

pub fn menu_text(moves: bool) -> &'static str {
    // SAFETY: it only asks for a number.
    let spanish = unsafe { GetUserDefaultUILanguage() } & 0x3FF == 0x0A;
    match (moves, spanish) {
        (false, true) => "Copiar con Fiu",
        (false, false) => "Copy with Fiu",
        (true, true) => "Mover con Fiu",
        (true, false) => "Move with Fiu",
    }
}

/// Whether the person wants Fiu to make the copies of the Explorer. Only if they said so.
pub fn is_default() -> bool {
    if cfg!(test) {
        return true;
    }
    let (mut value, mut length) = (0_u32, 4_u32);
    // SAFETY: there is room for the four bytes that `length` announces.
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Fiu"),
            w!("Explorer"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut length),
        )
    };
    found.is_ok() && value == 1
}

pub struct Request {
    pub files: Vec<PathBuf>,
    pub folder: PathBuf,
    /// They come from the clipboard, and somebody cut them.
    pub was_cut: bool,
}

impl Request {
    /// Everything that Windows solves in its own way, or better than Fiu, is left to it.
    pub fn is_for_fiu(&self) -> bool {
        let temporary = temporary_folders();
        let is_temporary =
            |path: &Path| temporary.iter().any(|folder| is_inside(path.as_os_str(), folder));
        let mut last = None;
        !self.files.is_empty()
            && self.folder.is_absolute()
            && self.files.iter().all(|file| {
                let parent = file.parent();
                // In the same folder, Windows makes a duplicate with another name. A folder does
                // not fit inside itself, and Windows explains it.
                file.is_absolute()
                    && parent.is_none_or(|parent| !same(parent, &self.folder))
                    && !is_inside(self.folder.as_os_str(), file.as_os_str())
                    // Programs that open packages leave there what was dragged from them, and
                    // delete it as soon as they can.
                    && (parent == last || {
                        last = parent;
                        !is_temporary(file)
                    })
            })
            && can_write(&self.folder)
    }

    /// Inside one drive Windows only changes the names, and it can undo it. And where an administrator
    /// is needed to delete the originals, Windows asks for permission and Fiu cannot.
    pub fn can_move(&self) -> bool {
        let Some(there) = drive_of(&self.folder) else { return false };
        let mut last = None;
        self.files.iter().all(|file| {
            let parent = file.parent();
            // A whole drive is not something to move.
            parent.is_some()
                && (parent == last || {
                    last = parent;
                    drive_of(file).is_some_and(|here| here != there) && can_delete(file)
                })
        })
    }

    /// Hands it over to Fiu. If it cannot be, Windows does it: what was dropped is never forgotten.
    pub fn start(self, moves: bool) {
        if hand_over(&self, moves).is_err() {
            // Apart, so that the Explorer goes on.
            let _ = thread::Builder::new().spawn(move || self.leave_to_windows(moves));
        } else if self.was_cut {
            forget_what_was_cut();
        }
    }

    fn leave_to_windows(&self, moves: bool) {
        let from: Vec<u16> =
            self.files.iter().flat_map(|file| file.as_os_str().encode_wide().chain([0])).collect();
        let from: Vec<u16> = from.into_iter().chain([0]).collect();
        let to: Vec<u16> = self.folder.as_os_str().encode_wide().chain([0, 0]).collect();
        let mut operation = SHFILEOPSTRUCTW {
            wFunc: if moves { FO_MOVE } else { FO_COPY },
            pFrom: PCWSTR(from.as_ptr()),
            pTo: PCWSTR(to.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR).0 as u16,
            ..Default::default()
        };
        // SAFETY: both lists end as Windows wants, and live through the call.
        unsafe { SHFileOperationW(&mut operation) };
    }
}

fn lower(text: &OsStr) -> String {
    text.to_string_lossy().trim_end_matches('\\').to_lowercase()
}

fn same(one: &Path, other: &Path) -> bool {
    lower(one.as_os_str()) == lower(other.as_os_str())
}

/// Or the folder itself.
fn is_inside(path: &OsStr, folder: &OsStr) -> bool {
    lower(path)
        .strip_prefix(&lower(folder))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// The one for temporary files, in short and in long.
fn temporary_folders() -> Vec<OsString> {
    let short = env::temp_dir();
    let long = fs::canonicalize(&short).ok();
    let long = long.map(|path| path.to_string_lossy().trim_start_matches(r"\\?\").to_owned());
    [Some(short.into_os_string()), long.map(OsString::from)].into_iter().flatten().collect()
}

/// Where an administrator is needed, Windows asks for permission and Fiu cannot.
fn can_write(folder: &Path) -> bool {
    const ADD_FILE: u32 = 0x2;
    const ADD_FOLDER: u32 = 0x4;
    /// Without it Windows does not open folders.
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let mut open = File::options();
    open.access_mode(ADD_FILE | ADD_FOLDER).custom_flags(BACKUP_SEMANTICS).open(folder).is_ok()
}

/// What Windows does after pasting what was cut: it cannot be pasted twice.
fn forget_what_was_cut() {
    // SAFETY: it is only emptied while it is open, and closed right after.
    unsafe {
        if OpenClipboard(None).is_ok() {
            _ = EmptyClipboard();
            _ = CloseClipboard();
        }
    }
}

/// Where the drive of a path begins, such as `D:\\` or a shared folder.
fn drive_of(path: &Path) -> Option<String> {
    let mut root = vec![0_u16; 32768];
    let path = HSTRING::from(path.as_os_str());
    // SAFETY: the text lives through the call, and the slice knows its length.
    unsafe { GetVolumePathNameW(&path, &mut root) }.ok()?;
    let end = root.iter().position(|&c| c == 0)?;
    Some(lower(&OsString::from_wide(&root[..end])))
}

/// Whether there is permission. That somebody is using it now is another matter.
fn can_delete(path: &Path) -> bool {
    const DELETE: u32 = 0x1_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut open = File::options();
    open.access_mode(DELETE).custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT);
    open.open(path).map_or_else(|error| error.raw_os_error() != Some(5), |_| true)
}

/// Opens Fiu, which passes it to its window if there is one open. The list goes in a file: a
/// selection may be too long for a command line.
fn hand_over(request: &Request, moves: bool) -> io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let program = program().ok_or(io::ErrorKind::NotFound)?;
    let ours = env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?;
    let ours = Path::new(&ours).join("Fiu");
    fs::create_dir_all(&ours)?;
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let list = ours.join(format!("request-{}-{number}.txt", process::id()));
    let result = File::create(&list)
        .and_then(|mut file| file.write_all(&written(request)))
        .and_then(|()| run(&program, &list, moves));
    if result.is_err() {
        let _ = fs::remove_file(&list);
    }
    result
}

/// Not with `Command`: it would pass on to Fiu everything that the Explorer has open to inherit.
fn run(program: &Path, list: &Path, moves: bool) -> io::Result<()> {
    let how = if moves { "--move " } else { "" };
    let line = format!("\"{}\" {how}--list \"{}\"", program.display(), list.display());
    let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
    // Staying in the folder of whoever calls could keep a drive from being ejected.
    let home = HSTRING::from(program.parent().unwrap_or(program).as_os_str());
    let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: the texts and the structures live through the call, and the handles are ours.
    unsafe {
        CreateProcessW(
            &HSTRING::from(program.as_os_str()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            &home,
            &start,
            &mut process,
        )?;
        _ = CloseHandle(process.hThread);
        _ = CloseHandle(process.hProcess);
    }
    Ok(())
}

/// The folder and the files, in the UTF-16 of Windows, with a zero between them. The window reads it.
fn written(request: &Request) -> Vec<u8> {
    let mut text: Vec<u16> = request.folder.as_os_str().encode_wide().collect();
    for file in &request.files {
        text.push(0);
        text.extend(file.as_os_str().encode_wide());
    }
    text.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_for_fiu(files: &[&str], folder: &Path) -> bool {
        let files = files.iter().map(PathBuf::from).collect();
        Request { files, folder: folder.to_owned(), was_cut: false }.is_for_fiu()
    }

    #[test]
    fn what_windows_does_in_its_own_way_is_left_to_it() {
        let folder = env::current_dir().unwrap();
        let inside = folder.join("a.txt");
        let itself = folder.to_str().unwrap().to_uppercase();
        assert!(is_for_fiu(&[r"Q:\photos", r"Q:\"], &folder));
        assert!(!is_for_fiu(&[], &folder));
        assert!(!is_for_fiu(&["photos"], &folder), "there is no telling where it is");
        assert!(!is_for_fiu(&[r"Q:\photos", inside.to_str().unwrap()], &folder), "a duplicate");
        assert!(!is_for_fiu(&[&itself], &folder), "inside itself");
        assert!(!is_for_fiu(&[folder.parent().unwrap().to_str().unwrap()], &folder));
        assert!(!is_for_fiu(&[r"Q:\photos"], &folder.join("it does not exist")));
    }

    #[test]
    fn moving_inside_one_drive_is_left_to_windows() {
        let folder = env::current_dir().unwrap();
        let can_move = |file: &str| {
            let files = vec![PathBuf::from(file)];
            Request { files, folder: folder.clone(), was_cut: true }.can_move()
        };
        assert!(!can_move(env::current_exe().unwrap().to_str().unwrap()));
        assert!(!can_move(r"Q:\"), "a whole drive");
        assert!(can_delete(&env::current_exe().unwrap()));
        assert!(!can_delete(Path::new(r"C:\Windows\explorer.exe")), "not even an administrator");
    }

    #[test]
    fn what_another_program_will_delete_is_not_ours() {
        let folder = env::current_dir().unwrap();
        for temporary in temporary_folders() {
            let file = Path::new(&temporary).join("7zE1234").join("photo.jpg");
            assert!(!is_for_fiu(&[r"Q:\photo.jpg", file.to_str().unwrap()], &folder), "{file:?}");
        }
    }

    #[test]
    fn a_folder_is_not_inside_another_that_starts_the_same() {
        let inside = |path: &str, folder: &str| is_inside(path.as_ref(), folder.as_ref());
        assert!(inside(r"C:\Photos\Trip", r"c:\photos\"));
        assert!(inside(r"C:\photos", r"C:\Photos"));
        assert!(!inside(r"C:\photos of today", r"C:\photos"));
    }
}
