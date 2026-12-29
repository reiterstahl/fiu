//! What the Explorer asks when somebody drops or pastes files in a folder.
//!
//! It lives inside the Explorer, so it does as little as possible: it adds "Copy with Fiu" and,
//! between drives, "Move with Fiu" to the menu that Windows prepares and, if the person wants, makes
//! it the default. Fiu itself runs apart.
//! Whenever something is not as expected it leaves the menu as it was, and Windows copies as usual.
#![cfg(windows)]

mod handler;
mod request;

use handler::Factory;
use std::ffi::c_void;
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_POINTER, HINSTANCE, S_FALSE,
};
use windows::Win32::System::Com::IClassFactory;
use windows::core::{BOOL, GUID, HRESULT, Interface};

/// Whoever the installer says that we are. The Explorer never lets go of a library, so every version
/// has another name and another number: the last eight digits, which installer/fiu.nsi chooses.
const CLASS: GUID = GUID::from_u128(0x6f1b_9d52_3c0e_4d7a_9a5e_f10c_0000_0000);

fn is_ours(class: &GUID) -> bool {
    class.to_u128() >> 32 == CLASS.to_u128() >> 32
}

/// A panic must never reach the Explorer: it would close every window that the person has open.
fn guarded<T>(work: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or(Err(E_FAIL.into()))
}

/// # Safety
/// Windows calls it with the pointers it documents.
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    interface: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if class.is_null() || interface.is_null() || object.is_null() {
        return E_POINTER;
    }
    let result = guarded(|| {
        // SAFETY: they are not null, and Windows says that they are valid.
        unsafe {
            *object = std::ptr::null_mut();
            if !is_ours(&*class) {
                return Err(CLASS_E_CLASSNOTAVAILABLE.into());
            }
            let factory: IClassFactory = Factory.into();
            factory.query(interface, object).ok()
        }
    });
    result.map_or_else(|error| error.code(), |()| HRESULT(0))
}

/// It stays loaded until the Explorer ends. It is small, and nobody has to count who uses it.
#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: HINSTANCE, reason: u32, _: *mut c_void) -> BOOL {
    const PROCESS_ATTACH: u32 = 1;
    if reason == PROCESS_ATTACH {
        request::remember(module);
    }
    BOOL(1)
}
