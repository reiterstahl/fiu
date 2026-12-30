//! When the window leaves on its own.
//!
//! When the Explorer calls Fiu nobody opened a window: they pasted some files. It only shows up if
//! the copy takes a while or there is something to say, and leaves on its own.

use crate::app::App;
use std::time::{Duration, Instant};

/// A copy that takes less than this does not need a window.
const BRIEF: Duration = Duration::from_millis(700);
/// How long the ending stays on the screen.
const GOODBYE: Duration = Duration::from_millis(1400);
/// The same, if the window was opened by the person.
const LONG_GOODBYE: Duration = Duration::from_millis(2000);

/// For a window that somebody opened: it closes when everything went well, unless they do not want.
#[derive(Default)]
pub struct Goodbye {
    since: Option<Instant>,
}

impl Goodbye {
    /// Whether it is time to leave. `in_use`: somebody is doing something with the window.
    pub fn is_over(&mut self, app: &App, in_use: bool, at: Instant) -> bool {
        if !app.leaves || !app.is_settled() {
            self.since = None;
            return false;
        }
        // Whoever was using it has seen the ending: it does not count again after that.
        at.duration_since(*self.since.get_or_insert(at)) >= LONG_GOODBYE && !in_use
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    Show,
    Leave,
}

pub struct Visit {
    since: Instant,
    shown: bool,
    /// Since when there is nothing left to do nor to say.
    ended: Option<Instant>,
}

impl Visit {
    pub fn new(at: Instant) -> Self {
        Self { since: at, shown: false, ended: None }
    }

    pub fn is_hidden(&self) -> bool {
        !self.shown
    }

    /// `looked_at`: the mouse is over the window.
    pub fn step(&mut self, app: &App, looked_at: bool, at: Instant) -> Step {
        // An old copy that is pending can wait until the person opens Fiu.
        let speaks = app.speaks();
        if app.is_busy() || speaks {
            self.ended = None;
        } else {
            let ended = *self.ended.get_or_insert(at);
            let is_seen = at.duration_since(ended) >= GOODBYE && !looked_at;
            if !self.shown || app.leaves && is_seen {
                return Step::Leave;
            }
        }
        if !self.shown && (speaks || at.duration_since(self.since) >= BRIEF) {
            self.shown = true;
            return Step::Show;
        }
        Step::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Button, Panel};
    use crate::looks::Looks;
    use fiu_lab::folder::Folder;
    use std::fs;

    fn until_idle(app: &mut App) {
        while app.is_busy() && !matches!(app.lanes[0].panel(), Panel::Question(_)) {
            std::thread::sleep(Duration::from_millis(5));
            app.tick(Instant::now());
        }
    }

    #[test]
    fn a_brief_copy_is_never_seen_and_a_question_always_is() {
        let folder = Folder::new();
        fs::write(folder.join("a.txt"), "hello").unwrap();
        fs::create_dir(folder.join("to")).unwrap();
        let (mut app, start) = (App::new(None, true, Looks::default()), Instant::now());
        let mut visit = Visit::new(start);
        app.bring(vec![folder.join("a.txt")], &folder.join("to"), false);
        assert_eq!(visit.step(&app, false, start), Step::Stay);
        until_idle(&mut app);
        assert_eq!(visit.step(&app, false, start), Step::Leave);
        assert!(visit.is_hidden());

        app.bring(vec![folder.join("a.txt")], &folder.join("to"), false);
        until_idle(&mut app);
        assert_eq!(visit.step(&app, false, start), Step::Show, "it already exists");
        let later = start + GOODBYE * 10;
        assert_eq!(visit.step(&app, false, later), Step::Stay, "it waits for the answer");
        app.press((app.lanes[0].id, Button::Skip), later);
        while app.is_busy() {
            app.tick(Instant::now());
        }
        assert_eq!(visit.step(&app, false, later), Step::Stay);
        assert_eq!(visit.step(&app, true, later + GOODBYE), Step::Stay, "somebody is reading it");
        assert_eq!(visit.step(&app, false, later + GOODBYE), Step::Leave);
    }

    #[test]
    fn a_window_that_was_opened_closes_only_if_everything_went_well() {
        let folder = Folder::new();
        fs::write(folder.join("a.txt"), "hello").unwrap();
        fs::create_dir(folder.join("to")).unwrap();
        let (mut app, start) = (App::new(None, true, Looks::default()), Instant::now());
        let mut goodbye = Goodbye::default();
        let late = start + LONG_GOODBYE * 10;
        let ends = |goodbye: &mut Goodbye, app: &App| {
            goodbye.since = None;
            !goodbye.is_over(app, false, late) && goodbye.is_over(app, false, late + LONG_GOODBYE)
        };
        assert!(!ends(&mut goodbye, &app), "nothing was copied yet");

        app.bring(vec![folder.join("a.txt")], &folder.join("to"), false);
        assert!(!ends(&mut goodbye, &app), "it is copying");
        until_idle(&mut app);
        assert!(ends(&mut goodbye, &app));
        assert!(!goodbye.is_over(&app, true, late + LONG_GOODBYE * 2), "somebody is using it");
        assert!(goodbye.is_over(&app, false, late + LONG_GOODBYE * 2), "nobody uses it anymore");
        app.leaves = false;
        assert!(!ends(&mut goodbye, &app), "the person wants it to stay");
        app.leaves = true;

        app.bring(vec![folder.join("not there.txt")], &folder.join("to"), false);
        until_idle(&mut app);
        assert!(!ends(&mut goodbye, &app), "there is something to read");

        app.bring(vec![folder.join("a.txt")], &folder.join("other"), false);
        until_idle(&mut app);
        assert!(ends(&mut goodbye, &app));
        app.lanes[0].stripped = 1;
        assert!(!ends(&mut goodbye, &app), "not everything that it had arrived");
        app.bring(vec![folder.join("a.txt")], &folder.join("another"), false);
        until_idle(&mut app);
        assert!(ends(&mut goodbye, &app), "that was about an earlier one");
    }

    #[test]
    fn a_long_copy_shows_up_and_trouble_stays() {
        let folder = Folder::new();
        fs::write(folder.join("a.txt"), "hello").unwrap();
        fs::create_dir(folder.join("to")).unwrap();
        let (mut app, start) = (App::new(None, true, Looks::default()), Instant::now());
        let mut visit = Visit::new(start);
        app.bring(vec![folder.join("a.txt")], &folder.join("to"), false);
        assert_eq!(visit.step(&app, false, start + BRIEF), Step::Show);
        until_idle(&mut app);

        app.bring(vec![folder.join("not there.txt")], &folder.join("to"), false);
        until_idle(&mut app);
        assert!(app.lanes[0].troubles().all > 0);
        assert_eq!(visit.step(&app, false, start + GOODBYE * 10), Step::Stay);
    }
}
