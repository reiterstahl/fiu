//! Keeps the computer from going to sleep in the middle of a copy. The screen may still go off.

use std::marker::PhantomData;
use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

/// While it exists, Windows does not go to sleep on its own. A person can still send it to sleep.
pub struct Awake(PhantomData<*const ()>);

impl Awake {
    /// Windows ties this to the thread that asks, which is why it cannot be sent to another one.
    #[expect(clippy::new_without_default, reason = "it does something, it is not just a value")]
    pub fn new() -> Self {
        // SAFETY: it only takes flags. If it fails, the copy goes on all the same.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        Self(PhantomData)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: it only takes flags.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}
