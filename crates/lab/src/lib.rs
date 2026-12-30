//! Test bench. Nothing here is part of the program people install.

pub mod faults;
#[cfg(windows)]
pub mod folder;
pub mod random;

#[cfg(windows)]
pub mod cloud;
#[cfg(windows)]
pub mod disk;
#[cfg(windows)]
pub mod failing;
#[cfg(windows)]
pub mod share;
