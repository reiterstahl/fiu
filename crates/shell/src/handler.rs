//! The object that the Explorer creates every time somebody drops or pastes something in a folder.
//!
//! Windows fills a menu with "Copy here" and its companions. After dropping with the right button it
//! shows it; after dropping with the left one or pasting, it runs its default item without showing
//! anything. That is why making "Copy with Fiu" or "Move with Fiu" the default is enough, and why
//! nothing changes when Windows was going to create a shortcut.

use crate::guarded;
use crate::request::{self, Request};
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOTIMPL, E_POINTER,
};
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IClassFactory, IClassFactory_Impl, IDataObject, STGMEDIUM,
    TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_MOVE, ReleaseStgMedium};
use windows::Win32::System::Registry::HKEY;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CFSTR_PREFERREDDROPEFFECT, CFSTR_SHELLIDLIST, CMINVOKECOMMANDINFO, DragQueryFileW,
    GPFIDL_DEFAULT, HDROP, IContextMenu, IContextMenu_Impl, IShellExtInit, IShellExtInit_Impl,
    SHGetPathFromIDListEx,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GMDI_USEDISABLED, GetMenuDefaultItem, HMENU, InsertMenuW, MF_BYPOSITION, MF_STRING,
    SetMenuDefaultItem,
};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, PSTR, Ref, implement};

/// The number of "Copy here" in the menu of Windows, in every language. If some day it is another,
/// Fiu stops being the default and Windows copies.
const COPY_HERE: u32 = 1;
/// The same of "Move here".
const MOVE_HERE: u32 = 2;

#[implement(IClassFactory)]
pub struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        interface: *const GUID,
        object: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        guarded(|| {
            if object.is_null() || interface.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: they are not null, and Windows says that they are valid.
            unsafe {
                *object = std::ptr::null_mut();
                if outer.is_some() {
                    return Err(CLASS_E_NOAGGREGATION.into());
                }
                let handler: IShellExtInit = Handler::default().into();
                handler.query(interface, object).ok()
            }
        })
    }

    /// The library never leaves, so there is nothing to lock.
    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

#[implement(IShellExtInit, IContextMenu)]
#[derive(Default)]
struct Handler(Mutex<Option<Request>>);

impl Handler {
    fn request(&self) -> MutexGuard<'_, Option<Request>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What Windows gave, until it is released.
struct Medium(STGMEDIUM);

impl Drop for Medium {
    fn drop(&mut self) {
        // SAFETY: it came from `GetData`, and nobody uses it again.
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

fn in_memory(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn format(name: PCWSTR) -> u16 {
    // SAFETY: the name is a constant.
    unsafe { RegisterClipboardFormatW(name) as u16 }
}

fn has(data: &IDataObject, name: PCWSTR) -> bool {
    // SAFETY: the description lives through the call.
    unsafe { data.QueryGetData(&in_memory(format(name))) }.is_ok()
}

/// The files, if it is about files with a path of their own.
fn files_of(data: &IDataObject) -> Vec<PathBuf> {
    // SAFETY: the medium lives until the last path is read. With no buffer, Windows says how many
    // files there are or how long a path is, and each slice knows its length.
    unsafe {
        let Ok(medium) = data.GetData(&in_memory(CF_HDROP.0)).map(Medium) else {
            return Vec::new();
        };
        let drop = HDROP(medium.0.u.hGlobal.0);
        (0..DragQueryFileW(drop, u32::MAX, None))
            .map(|i| {
                let mut text = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                let length = DragQueryFileW(drop, i, Some(&mut text)) as usize;
                PathBuf::from(OsString::from_wide(&text[..length]))
            })
            .collect()
    }
}

/// Whether they were cut, and not copied. Only what is pasted says it.
fn was_cut(data: &IDataObject) -> bool {
    // SAFETY: the medium lives until the number is read, and it is only read if it is there.
    let effect = unsafe {
        let wanted = in_memory(format(CFSTR_PREFERREDDROPEFFECT));
        let Ok(medium) = data.GetData(&wanted).map(Medium) else { return false };
        let block = medium.0.u.hGlobal;
        let from = GlobalLock(block).cast::<u32>();
        let is_there = !from.is_null() && GlobalSize(block) >= 4;
        let effect = if is_there { from.read_unaligned() } else { 0 };
        _ = GlobalUnlock(block);
        effect
    };
    effect & DROPEFFECT_MOVE.0 != 0 && effect & DROPEFFECT_COPY.0 == 0
}

impl IShellExtInit_Impl for Handler_Impl {
    fn Initialize(
        &self,
        folder: *const ITEMIDLIST,
        data: Ref<IDataObject>,
        _: HKEY,
    ) -> windows::core::Result<()> {
        guarded(|| {
            *self.request() = None;
            let data = data.ok()?;
            // Without the list of the shell it was not dragged from a folder: it may be a program
            // that deletes its files as soon as they are dropped.
            if folder.is_null() || !has(data, CFSTR_SHELLIDLIST) {
                return Err(E_FAIL.into());
            }
            let mut path = vec![0_u16; 32768];
            // SAFETY: Windows gives a valid folder, and the slice knows its length.
            unsafe { SHGetPathFromIDListEx(folder, &mut path, GPFIDL_DEFAULT) }.ok()?;
            let end = path.iter().position(|&c| c == 0).unwrap_or(0);
            let folder = PathBuf::from(OsString::from_wide(&path[..end]));
            let request = Request { files: files_of(data), folder, was_cut: was_cut(data) };
            // Whatever it does not understand is left to Windows.
            if !request.is_for_fiu()
                || request.was_cut && !request.can_move()
                || request::program().is_none()
            {
                return Err(E_FAIL.into());
            }
            *self.request() = Some(request);
            Ok(())
        })
    }
}

impl IContextMenu_Impl for Handler_Impl {
    fn QueryContextMenu(&self, menu: HMENU, index: u32, first: u32, last: u32, _: u32) -> HRESULT {
        let added = guarded(|| {
            let can_move = match &*self.request() {
                Some(request) if last > first => request.can_move(),
                _ => return Ok(0),
            };
            // SAFETY: the menu is the one that Windows is preparing, and each text lives through the
            // call, which copies it.
            unsafe {
                let default = GetMenuDefaultItem(menu, 0, GMDI_USEDISABLED);
                // Copying is always there, and has the first number. Moving goes below it.
                for (place, moves) in [(1, true), (0, false)] {
                    if moves && !can_move {
                        continue;
                    }
                    let text = request::menu_text(moves).encode_utf16().chain([0]);
                    let text: Vec<u16> = text.collect();
                    let text = PCWSTR(text.as_ptr());
                    let item = first + place;
                    InsertMenuW(menu, index, MF_BYPOSITION | MF_STRING, item as usize, text)?;
                    let instead = if moves { MOVE_HERE } else { COPY_HERE };
                    if default == instead && request::is_default() {
                        SetMenuDefaultItem(menu, item, 0)?;
                    }
                }
            }
            Ok(if can_move { 2 } else { 1 })
        });
        // How many numbers of the menu it uses.
        HRESULT(added.unwrap_or(0))
    }

    fn InvokeCommand(&self, info: *const CMINVOKECOMMANDINFO) -> windows::core::Result<()> {
        guarded(|| {
            // SAFETY: Windows gives a valid structure, or none.
            let info = unsafe { info.as_ref() }.ok_or(E_INVALIDARG)?;
            // It is the number of the item, or a text that only other programs would send.
            let moves = match info.lpVerb.0.addr() {
                0 => false,
                1 => true,
                _ => return Err(E_INVALIDARG.into()),
            };
            let request = self.request().take().ok_or(E_FAIL)?;
            request.start(moves);
            Ok(())
        })
    }

    fn GetCommandString(
        &self,
        _: usize,
        _: u32,
        _: *const u32,
        _: PSTR,
        _: u32,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DllGetClassObject;
    use std::fs;
    use std::path::Path;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::Shell::{
        BHID_DataObject, ILCreateFromPathW, ILFree, IShellItem, SHCreateItemFromParsingName,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetMenuItemCount,
    };
    use windows::core::{HSTRING, w};

    /// The menu after dropping a file somewhere: how many items it has, and which is the default.
    fn menu(file: &Path, folder: &Path, default: u32) -> (i32, u32) {
        // SAFETY: what Windows does when somebody drops a file. Everything lives through each call.
        unsafe {
            _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let mut factory = std::ptr::null_mut();
            DllGetClassObject(&crate::CLASS, &IClassFactory::IID, &mut factory).ok().unwrap();
            let factory = IClassFactory::from_raw(factory);
            let handler: IShellExtInit = factory.CreateInstance(None).unwrap();
            let item: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(file.as_os_str()), None).unwrap();
            let data: IDataObject = item.BindToHandler(None, &BHID_DataObject).unwrap();
            let target = ILCreateFromPathW(&HSTRING::from(folder.as_os_str()));
            let ready = handler.Initialize(Some(target), &data, None);
            ILFree(Some(target));

            let menu = CreatePopupMenu().unwrap();
            AppendMenuW(menu, MF_STRING, 1, w!("Copy here")).unwrap();
            AppendMenuW(menu, MF_STRING, 2, w!("Move here")).unwrap();
            SetMenuDefaultItem(menu, default, 0).unwrap();
            if ready.is_ok() {
                let handler: IContextMenu = handler.cast().unwrap();
                let added = handler.QueryContextMenu(menu, 0, 100, 200, 0).0;
                assert_eq!(GetMenuItemCount(Some(menu)), 2 + added);
            }
            let result =
                (GetMenuItemCount(Some(menu)), GetMenuDefaultItem(menu, 0, GMDI_USEDISABLED));
            DestroyMenu(menu).unwrap();
            result
        }
    }

    #[test]
    fn it_only_takes_the_place_of_a_copy() {
        // Not in the folder for temporary files: that one is never for Fiu.
        let here = std::env::current_exe().unwrap().with_extension("test");
        let _ = fs::remove_dir_all(&here);
        fs::create_dir_all(here.join("to")).unwrap();
        let file = here.join("a file.txt");
        fs::write(&file, "hello").unwrap();

        assert_eq!(menu(&file, &here.join("to"), 1), (3, 100), "a copy");
        assert_eq!(
            menu(&file, &here.join("to"), 2),
            (3, 2),
            "in the same drive moving stays with Windows"
        );
        assert_eq!(menu(&file, &here, 1), (2, 1), "a duplicate stays with Windows");
        fs::remove_dir_all(&here).unwrap();
    }

    #[test]
    fn it_does_not_answer_for_others() {
        let mut object = std::ptr::null_mut();
        // SAFETY: every pointer is valid.
        let answer =
            unsafe { DllGetClassObject(&IClassFactory::IID, &IClassFactory::IID, &mut object) };
        assert!(answer.is_err() && object.is_null());
    }
}
