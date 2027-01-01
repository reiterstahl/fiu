//! The copy engine. It knows nothing about the command line or the window.

pub mod checkpoint;
pub mod control;
pub mod list;

#[cfg(windows)]
pub mod awake;
#[cfg(windows)]
pub mod cloud;
#[cfg(windows)]
pub mod copy;
#[cfg(windows)]
pub mod journal;
#[cfg(windows)]
pub mod operation;
#[cfg(windows)]
pub mod volume;
#[cfg(windows)]
pub mod win32;
