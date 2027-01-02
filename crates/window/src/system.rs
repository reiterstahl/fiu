//! What the window asks of Windows and is not about windows: preferences, the clipboard, the
//! dialogs to choose files and the taskbar.

use crate::looks::Looks;
use crate::view::{Bar, State};
use crate::words;
use fiu_core::copy::Naming;
use fiu_core::copy::audit::EXTENSION;
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    CFSTR_PREFERREDDROPEFFECT, DragQueryFileW, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM,
    FOS_NODEREFERENCELINKS, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, HDROP,
    IFileOpenDialog, IShellItem, ITaskbarList3, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
    ShellExecuteW, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
    TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

const KEY: PCWSTR = w!("Software\\Fiu");
const VERIFY: PCWSTR = w!("Verify");
const EXPLORER: PCWSTR = w!("Explorer");
const SUMS: PCWSTR = w!("Sums");
const LEAVE: PCWSTR = w!("Leave");
/// Where the installer tells the Explorer about Fiu.
const HANDLER: PCWSTR = w!("Software\\Classes\\Directory\\shellex\\DragDropHandlers\\Fiu");
const FOLDER: PCWSTR = w!("LastFolder");
const SHADE: PCWSTR = w!("Theme");
const ACCENT: PCWSTR = w!("Accent");
const EDGE: PCWSTR = w!("Edge");
const NAMING: PCWSTR = w!("Naming");

fn number(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut value, mut length) = (0_u32, 4_u32);
    let to: *mut c_void = (&raw mut value).cast();
    // SAFETY: `to` has room for the four bytes that `length` announces.
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(to),
            Some(&mut length),
        )
    };
    found.is_ok().then_some(value)
}

fn save(name: PCWSTR, kind: REG_VALUE_TYPE, bytes: *const c_void, length: usize) {
    // A preference that cannot be saved is not worth an interruption.
    // SAFETY: whoever calls gives as many bytes as it says.
    unsafe {
        _ = RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, kind.0, Some(bytes), length as u32)
    };
}

/// On unless somebody turned it off.
pub fn verifies() -> bool {
    number(KEY, VERIFY) != Some(0)
}

fn save_yes(name: PCWSTR, yes: bool) {
    let value = u32::from(yes);
    save(name, REG_DWORD, (&raw const value).cast(), 4);
}

pub fn save_verifies(yes: bool) {
    save_yes(VERIFY, yes);
}

/// Whether each copy leaves a list of sums. Off until somebody asks for it.
pub fn sums() -> bool {
    number(KEY, SUMS) == Some(1)
}

pub fn save_sums(yes: bool) {
    save_yes(SUMS, yes);
}

/// Whether the window closes by itself. On unless somebody turned it off.
pub fn leaves() -> bool {
    number(KEY, LEAVE) != Some(0)
}

pub fn save_leaves(yes: bool) {
    save_yes(LEAVE, yes);
}

/// How a file is called when it stays next to another one with its name.
pub fn naming() -> Naming {
    let saved = number(KEY, NAMING).unwrap_or(0);
    Naming::ALL.get(saved as usize).copied().unwrap_or_default()
}

pub fn save_naming(naming: Naming) {
    let value = naming as u32;
    save(NAMING, REG_DWORD, (&raw const value).cast(), 4);
}

/// Whether Fiu makes the copies of the Explorer, or `None` if it is not installed there.
pub fn copies_for_explorer() -> Option<bool> {
    text(HANDLER, PCWSTR::null())?;
    Some(number(KEY, EXPLORER) == Some(1))
}

pub fn save_copies_for_explorer(yes: bool) {
    save_yes(EXPLORER, yes);
}

pub fn looks() -> Looks {
    let saved = |name| number(KEY, name).unwrap_or(0);
    Looks::saved(saved(SHADE), saved(ACCENT), number(KEY, EDGE) != Some(0))
}

pub fn save_looks(looks: Looks) {
    save_yes(EDGE, !looks.bare);
    for (name, value) in [(SHADE, looks.shade as u32), (ACCENT, looks.accent as u32)] {
        save(name, REG_DWORD, (&raw const value).cast(), 4);
    }
}

fn text(key: PCWSTR, name: PCWSTR) -> Option<HSTRING> {
    let mut text = vec![0_u16; 1024];
    let mut length = (text.len() * 2) as u32;
    let to: *mut c_void = text.as_mut_ptr().cast();
    // SAFETY: `to` has room for the bytes that `length` announces.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(to),
            Some(&mut length),
        )
        .ok()
        .ok()?;
    }
    let end = text.iter().position(|&c| c == 0)?;
    Some(HSTRING::from_wide(&text[..end]))
}

fn save_folder(folder: &Path) {
    let text: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    save(FOLDER, REG_SZ, text.as_ptr().cast(), text.len() * 2);
}

pub fn is_dark() -> bool {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    number(key, w!("AppsUseLightTheme")) == Some(0)
}

pub fn is_spanish() -> bool {
    // SAFETY: it only asks for a number.
    unsafe { GetUserDefaultUILanguage() & 0x3FF == 0x0A }
}

/// The files that were dropped, or copied in the Explorer.
pub fn files_of(drop: HDROP) -> Vec<PathBuf> {
    // SAFETY: with no buffer it only says how many there are, or how long a path is.
    let (count, length) = unsafe {
        (DragQueryFileW(drop, u32::MAX, None), |i| DragQueryFileW(drop, i, None) as usize)
    };
    (0..count)
        .map(|i| {
            let mut text = vec![0; length(i) + 1];
            // SAFETY: the slice knows its length.
            let written = unsafe { DragQueryFileW(drop, i, Some(&mut text)) } as usize;
            PathBuf::from(OsString::from_wide(&text[..written]))
        })
        .collect()
}

struct Clipboard;

impl Clipboard {
    fn open(window: HWND) -> Option<Self> {
        // SAFETY: the window is ours.
        unsafe { OpenClipboard(Some(window)) }.ok().map(|()| Self)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: it only exists while the clipboard is open.
        unsafe { _ = CloseClipboard() };
    }
}

/// The files that were copied or cut in the Explorer, and whether they were cut.
pub fn copied_files(window: HWND) -> (Vec<PathBuf>, bool) {
    let Some(_open) = Clipboard::open(window) else { return (Vec::new(), false) };
    // SAFETY: the clipboard is open, and it owns what it gives.
    let files = match unsafe { GetClipboardData(u32::from(CF_HDROP.0)) } {
        Ok(data) => files_of(HDROP(data.0)),
        Err(_) => Vec::new(),
    };
    (files, were_cut() == Some(true))
}

/// The clipboard has to be open.
fn were_cut() -> Option<bool> {
    // SAFETY: the name lives through the call, and the clipboard is open and owns what it gives. It
    // is only read if it has room for the number, and while it is locked.
    unsafe {
        let format = RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT);
        let block = HGLOBAL(GetClipboardData(format).ok()?.0);
        if GlobalSize(block) < size_of::<u32>() {
            return None;
        }
        let effect = GlobalLock(block).cast::<u32>();
        let how = (!effect.is_null()).then(|| effect.read_unaligned());
        _ = GlobalUnlock(block);
        // Somebody who allows both did not choose moving.
        how.map(|how| how & (DROPEFFECT_MOVE.0 | DROPEFFECT_COPY.0) == DROPEFFECT_MOVE.0)
    }
}

pub fn copy_text(window: HWND, text: &str) {
    let Some(_open) = Clipboard::open(window) else { return };
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the block has room for the whole text, and once the clipboard accepts it, it is not
    // ours. If it does not accept it, a few bytes are lost.
    unsafe {
        let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2) else { return };
        let to = GlobalLock(block);
        if to.is_null() {
            return;
        }
        text.as_ptr().copy_to_nonoverlapping(to.cast(), text.len());
        _ = GlobalUnlock(HGLOBAL(block.0));
        _ = EmptyClipboard();
        _ = SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(block.0)));
    }
}

fn path_of(item: &IShellItem) -> windows::core::Result<PathBuf> {
    // SAFETY: the text is ours until it is freed, and it is copied before.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path)
    }
}

/// What to ask for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Files,
    Folders,
    /// Where to copy, or where to move.
    Destination {
        moves: bool,
    },
    /// A list of sums, the folder that it is about, and one to make a list of.
    List,
    FolderOfList,
    FolderToList,
}

fn dialog(window: HWND, ask: Ask) -> windows::core::Result<Vec<PathBuf>> {
    let (title, button) = match ask {
        Ask::Files | Ask::Folders => ("", ""),
        Ask::Destination { moves: true } => (words::where_to_move(), words::move_here()),
        Ask::Destination { moves: false } => (words::where_to(), words::copy_here()),
        Ask::List => (words::which_list(), words::check_it()),
        Ask::FolderOfList => (words::which_folder(), words::check_it()),
        Ask::FolderToList => (words::list_which(), words::make_it()),
    };
    // SAFETY: COM is ready in this thread, and every object lives through its calls.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        if !matches!(ask, Ask::Files | Ask::List) {
            options |= FOS_PICKFOLDERS;
        } else {
            // A shortcut is copied as it is.
            options |= FOS_NODEREFERENCELINKS;
        }
        if matches!(ask, Ask::Files | Ask::Folders) {
            options |= FOS_ALLOWMULTISELECT;
        }
        dialog.SetOptions(options)?;
        if !title.is_empty() {
            dialog.SetTitle(&HSTRING::from(title))?;
            dialog.SetOkButtonLabel(&HSTRING::from(button))?;
        }
        if ask == Ask::List {
            let names = [words::lists(), words::all_files()].map(HSTRING::from);
            let specs = [HSTRING::from(format!("*.{EXTENSION}")), HSTRING::from("*.*")];
            let kind = |at: usize| COMDLG_FILTERSPEC {
                pszName: PCWSTR(names[at].as_ptr()),
                pszSpec: PCWSTR(specs[at].as_ptr()),
            };
            dialog.SetFileTypes(&[kind(0), kind(1)])?;
        }
        if matches!(ask, Ask::Destination { .. })
            && let Some(last) = text(KEY, FOLDER)
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&last, None)
        {
            dialog.SetFolder(&item)?;
        }
        dialog.Show(Some(window))?;
        let results = dialog.GetResults()?;
        (0..results.GetCount()?).map(|i| path_of(&results.GetItemAt(i)?)).collect()
    }
}

/// Empty if the person changed their mind.
pub fn choose(window: HWND, folder: bool) -> Vec<PathBuf> {
    dialog(window, if folder { Ask::Folders } else { Ask::Files }).unwrap_or_default()
}

pub fn choose_destination(window: HWND, moves: bool) -> Option<PathBuf> {
    let folder = dialog(window, Ask::Destination { moves }).ok()?.pop()?;
    save_folder(&folder);
    Some(folder)
}

pub fn choose_list(window: HWND) -> Option<PathBuf> {
    dialog(window, Ask::List).ok()?.pop()
}

/// The folder that a list is about, or else one to make a list of.
pub fn choose_folder(window: HWND, has_list: bool) -> Option<PathBuf> {
    dialog(window, if has_list { Ask::FolderOfList } else { Ask::FolderToList }).ok()?.pop()
}

/// Shows a folder in the Explorer.
pub fn open(window: HWND, folder: &Path) {
    // With anything else this could run a program.
    if folder.is_dir() {
        let folder = HSTRING::from(folder.as_os_str());
        // SAFETY: the texts live through the call.
        unsafe { ShellExecuteW(Some(window), w!("explore"), &folder, None, None, SW_SHOWNORMAL) };
    }
}

/// The progress over the icon in the taskbar.
pub struct Taskbar {
    list: ITaskbarList3,
    last: Option<(State, u64)>,
}

impl Taskbar {
    pub fn new() -> Option<Self> {
        // SAFETY: COM is ready in this thread.
        unsafe {
            let list: ITaskbarList3 =
                CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
            list.HrInit().ok()?;
            Some(Self { list, last: None })
        }
    }

    pub fn show(&mut self, window: HWND, bar: &Bar) {
        const WHOLE: u64 = 1000;
        // What comes from the cloud is not copied yet, but something is happening.
        let is_downloading = bar.state == State::Going && bar.downloaded.is_some();
        let state = if is_downloading { State::Counting } else { bar.state };
        let now = (state, (f64::from(bar.finished) * WHOLE as f64) as u64);
        if self.last == Some(now) {
            return;
        }
        self.last = Some(now);
        let flag = match state {
            State::Nothing => TBPF_NOPROGRESS,
            State::Counting => TBPF_INDETERMINATE,
            State::Going => TBPF_NORMAL,
            State::Paused => TBPF_PAUSED,
            State::Asking => TBPF_ERROR,
        };
        // SAFETY: the window is ours. If the taskbar does not answer, nothing is lost.
        unsafe {
            _ = self.list.SetProgressState(window, flag);
            if !matches!(state, State::Nothing | State::Counting) {
                _ = self.list.SetProgressValue(window, now.1, WHOLE);
            }
        }
    }
}
