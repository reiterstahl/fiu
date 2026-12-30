//! How somebody stops a copy, for a while or for good, from any thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

pub struct Control {
    cancelled: AtomicBool,
    keep: AtomicBool,
    paused: AtomicBool,
    /// Whoever is waiting because of a pause.
    waiting: Mutex<()>,
    changed: Condvar,
    patience: Duration,
}

/// A disk that was asleep takes some ten seconds to answer.
const PATIENCE: Duration = Duration::from_secs(30);

impl Default for Control {
    fn default() -> Self {
        Self::new()
    }
}

impl Control {
    pub const fn new() -> Self {
        Self::with_patience(PATIENCE)
    }

    /// How long a disk may go without answering before that file is left aside.
    pub const fn with_patience(patience: Duration) -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            keep: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            waiting: Mutex::new(()),
            changed: Condvar::new(),
            patience,
        }
    }

    /// For good. What was halfway is deleted, and what was done stays.
    pub fn cancel(&self) {
        self.set(&self.cancelled, true);
    }

    /// For now. A big file that is halfway stays there, to go on from that point another day, and
    /// every file and drive is let go.
    pub fn postpone(&self) {
        // Before, or somebody could notice that it stopped and not why.
        self.keep.store(true, Ordering::SeqCst);
        self.cancel();
    }

    /// Whether what is halfway will be useful later.
    pub fn is_postponed(&self) -> bool {
        self.keep.load(Ordering::SeqCst)
    }

    /// What is halfway waits where it is, with its files open.
    pub fn pause(&self) {
        self.set(&self.paused, true);
    }

    pub fn go_on(&self) {
        self.set(&self.paused, false);
    }

    /// What [`Control::with_patience`] was given, or half a minute.
    pub fn patience(&self) -> Duration {
        self.patience
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// Waits while it is paused, and says whether to go on.
    pub fn may_go_on(&self) -> bool {
        if self.is_paused() {
            let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            let stay = |_: &mut ()| self.is_paused() && !self.is_cancelled();
            drop(self.changed.wait_while(waiting, stay));
        }
        !self.is_cancelled()
    }

    fn set(&self, flag: &AtomicBool, value: bool) {
        // With the lock, nobody can look at the flag and fall asleep right after it changed.
        let _waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        flag.store(value, Ordering::SeqCst);
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use std::thread;

    #[test]
    fn a_pause_holds_everybody_until_it_ends_or_is_cancelled() {
        for cancel in [false, true] {
            let (control, passed) = (Control::new(), AtomicU32::new(0));
            assert!(control.may_go_on());
            control.pause();
            thread::scope(|scope| {
                let waiting: Vec<_> = (0..4)
                    .map(|_| {
                        scope.spawn(|| {
                            let go_on = control.may_go_on();
                            passed.fetch_add(1, Ordering::SeqCst);
                            go_on
                        })
                    })
                    .collect();
                thread::sleep(Duration::from_millis(50));
                assert_eq!(passed.load(Ordering::SeqCst), 0);
                if cancel {
                    control.cancel()
                } else {
                    control.go_on()
                }
                waiting.into_iter().for_each(|w| assert_eq!(w.join().unwrap(), !cancel));
            });
        }
    }
}
