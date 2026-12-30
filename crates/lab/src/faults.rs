//! Checkpoints that misbehave on purpose.

use fiu_core::checkpoint::{Checkpoint, Step};
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// Reports a system error at one step.
pub struct FailAt {
    pub step: Step,
    /// The code Windows would return, such as 112 for a full disk.
    pub os_error: i32,
}

impl Checkpoint for FailAt {
    fn reached(&self, step: Step, _: &Path) -> io::Result<()> {
        if step == self.step { Err(io::Error::from_raw_os_error(self.os_error)) } else { Ok(()) }
    }
}

/// Aborting would do too, but Windows takes two seconds to write a report about it.
fn die() -> ! {
    #[cfg(windows)]
    // SAFETY: that handle always means this process, and there is nothing after this.
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        TerminateProcess(GetCurrentProcess(), 99)
    };
    std::process::abort()
}

/// Ends the process at one step, with no cleanup of any kind, like a power cut would.
pub struct CrashAt(pub Step);

impl Checkpoint for CrashAt {
    fn reached(&self, step: Step, _: &Path) -> io::Result<()> {
        if step == self.0 {
            die();
        }
        Ok(())
    }
}

/// Ends the process the same way once so many steps have gone by, whichever they are.
pub struct CrashAfter(pub AtomicUsize);

impl Checkpoint for CrashAfter {
    fn reached(&self, _: Step, _: &Path) -> io::Result<()> {
        if self.0.fetch_sub(1, Ordering::Relaxed) == 0 {
            die();
        }
        Ok(())
    }
}

/// Does something at one step, such as changing a file behind the engine's back.
pub struct DoAt<F>(pub Step, pub F);

impl<F: Fn(&Path) + Sync> Checkpoint for DoAt<F> {
    fn reached(&self, step: Step, file: &Path) -> io::Result<()> {
        if step == self.0 {
            (self.1)(file);
        }
        Ok(())
    }
}

/// Holds the engine at one step until the test lets it go.
pub struct PauseAt {
    step: Step,
    arrived: Sender<()>,
    resume: Mutex<Receiver<()>>,
}

/// The test's side of a [`PauseAt`].
pub struct Held {
    arrived: Receiver<()>,
    resume: Sender<()>,
}

pub fn pause_at(step: Step) -> (PauseAt, Held) {
    let (arrived, has_arrived) = channel();
    let (resume, can_resume) = channel();
    let engine = PauseAt { step, arrived, resume: Mutex::new(can_resume) };
    (engine, Held { arrived: has_arrived, resume })
}

impl Held {
    /// Waits for the engine to stop at the step. The limit only keeps a broken test from hanging.
    pub fn wait(&self, limit: Duration) -> Result<(), RecvTimeoutError> {
        self.arrived.recv_timeout(limit)
    }

    pub fn resume(&self) {
        // If the engine is already gone there is nobody to let go.
        let _ = self.resume.send(());
    }
}

impl Checkpoint for PauseAt {
    fn reached(&self, step: Step, _: &Path) -> io::Result<()> {
        if step != self.step {
            return Ok(());
        }
        let resume =
            self.resume.lock().map_err(|_| io::Error::other("a paused thread panicked"))?;
        self.arrived.send(()).map_err(|_| io::Error::other("the test stopped listening"))?;
        resume.recv().map_err(|_| io::Error::other("the test never resumed the engine"))
    }
}
