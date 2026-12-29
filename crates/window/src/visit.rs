//! When the Explorer calls Fiu nobody opened a window: they pasted some files. It only shows up if
//! the copy takes a while or there is something to say, and leaves on its own.

use crate::app::{App, Panel};
use crate::runner::Phase;
use std::time::{Duration, Instant};

/// A copy that takes less than this does not need a window.
const BRIEF: Duration = Duration::from_millis(700);
/// How long the ending stays on the screen.
const GOODBYE: Duration = Duration::from_millis(2500);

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
        let waits = app.sight.as_ref().is_some_and(|sight| sight.phase == Phase::Waiting);
        // An old copy that was left halfway can wait until the person opens Fiu.
        let speaks = waits || !matches!(app.panel(), Panel::Nothing | Panel::Offer(_));
        if app.is_busy() || speaks || (self.shown && looked_at) {
            self.ended = None;
        } else {
            let ended = *self.ended.get_or_insert(at);
            if !self.shown || at.duration_since(ended) >= GOODBYE {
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
    use crate::app::Button;
    use fiu_lab::folder::Folder;
    use std::fs;

    fn until_idle(app: &mut App) {
        while app.is_busy() && !matches!(app.panel(), Panel::Question(_)) {
            std::thread::sleep(Duration::from_millis(5));
            app.tick(Instant::now());
        }
    }

    #[test]
    fn a_brief_copy_is_never_seen_and_a_question_always_is() {
        let folder = Folder::new();
        fs::write(folder.join("a.txt"), "hello").unwrap();
        fs::create_dir(folder.join("to")).unwrap();
        let (mut app, start) = (App::new(None, true), Instant::now());
        let mut visit = Visit::new(start);
        app.copy(vec![folder.join("a.txt")], &folder.join("to"));
        assert_eq!(visit.step(&app, false, start), Step::Stay);
        until_idle(&mut app);
        assert_eq!(visit.step(&app, false, start), Step::Leave);
        assert!(visit.is_hidden());

        app.copy(vec![folder.join("a.txt")], &folder.join("to"));
        until_idle(&mut app);
        assert_eq!(visit.step(&app, false, start), Step::Show, "it already exists");
        let later = start + GOODBYE * 10;
        assert_eq!(visit.step(&app, false, later), Step::Stay, "it waits for the answer");
        app.press(Button::Skip, later);
        while app.is_busy() {
            app.tick(Instant::now());
        }
        assert_eq!(visit.step(&app, false, later), Step::Stay);
        assert_eq!(visit.step(&app, true, later + GOODBYE), Step::Stay, "somebody is reading it");
        assert_eq!(visit.step(&app, false, later + GOODBYE * 2), Step::Stay);
        assert_eq!(visit.step(&app, false, later + GOODBYE * 4), Step::Leave);
    }

    #[test]
    fn a_long_copy_shows_up_and_trouble_stays() {
        let folder = Folder::new();
        fs::write(folder.join("a.txt"), "hello").unwrap();
        fs::create_dir(folder.join("to")).unwrap();
        let (mut app, start) = (App::new(None, true), Instant::now());
        let mut visit = Visit::new(start);
        app.copy(vec![folder.join("a.txt")], &folder.join("to"));
        assert_eq!(visit.step(&app, false, start + BRIEF), Step::Show);
        until_idle(&mut app);

        app.copy(vec![folder.join("not there.txt")], &folder.join("to"));
        until_idle(&mut app);
        assert!(!app.troubles.is_empty());
        assert_eq!(visit.step(&app, false, start + GOODBYE * 10), Step::Stay);
    }
}
