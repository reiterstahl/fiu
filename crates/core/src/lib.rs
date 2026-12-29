//! The copy engine. It knows nothing about the command line or the window.

pub mod checkpoint;
#[cfg(windows)]
pub mod copy;
#[cfg(windows)]
pub mod win32;
