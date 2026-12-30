//! The window of Fiu.
#![cfg_attr(not(test), windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod canvas;
#[cfg(windows)]
mod list;
#[cfg(windows)]
mod looks;
#[cfg(windows)]
mod pace;
#[cfg(windows)]
mod paint;
#[cfg(windows)]
mod picture;
#[cfg(windows)]
mod runner;
#[cfg(windows)]
mod system;
#[cfg(windows)]
mod view;
#[cfg(windows)]
mod visit;
#[cfg(windows)]
mod window;
#[cfg(windows)]
mod words;

fn main() {
    #[cfg(windows)]
    if !picture::serve()
        && let Err(error) = window::run()
    {
        window::complain(&error);
    }
}
