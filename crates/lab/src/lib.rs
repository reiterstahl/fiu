//! Test bench. Nothing here is part of the program people install.

pub mod faults;

#[cfg(windows)]
pub mod disk;
#[cfg(windows)]
pub mod file;
