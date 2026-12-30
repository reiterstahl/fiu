//! What the person takes out of a copy, or puts back into it, at any moment.
//!
//! Taking something out never deletes an original nor anything that had already arrived: it only
//! means that nobody is going to copy it. What is said about a folder counts for everything inside,
//! except where something closer was said.

use super::ledger::{Ledger, Tally};
use crate::journal::{Journal, Notes};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Paths go from the root of the copy, as in [`Problem::relative`](super::Problem::relative).
#[derive(Default)]
pub struct Unwanted {
    /// Almost always nothing was said, and this is asked for every block.
    any: AtomicBool,
    inside: Mutex<Inside>,
    ledger: Mutex<Ledger>,
}

#[derive(Default)]
struct Inside {
    said: Said,
    /// What a copy went by without copying it.
    passed: HashSet<PathBuf>,
    /// What was put back into a folder that is still out, and somebody already went for.
    fetched: HashSet<PathBuf>,
    /// Everything that was put back.
    back: HashSet<PathBuf>,
    /// Where to write it down, while a copy is running.
    notes: Option<Notes>,
    unwritten: Vec<(PathBuf, bool)>,
    is_over: bool,
}

/// Whether each thing is out. The closest one decides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Said(HashMap<PathBuf, bool>);

impl Said {
    pub fn say(&mut self, path: &Path, is_out: bool) {
        // It counts for everything inside, whatever was said before.
        self.0.retain(|other, _| !other.starts_with(path));
        if self.is_out(path) != is_out {
            self.0.insert(path.to_owned(), is_out);
        }
    }

    pub fn is_out(&self, path: &Path) -> bool {
        path.ancestors().find_map(|above| self.0.get(above).copied()).unwrap_or_default()
    }

    /// Whether something was said about what is inside.
    fn has_inside(&self, path: &Path) -> bool {
        self.0.keys().any(|other| other != path && other.starts_with(path))
    }
}

/// What to go back for. The closest one decides: `false` is what somebody already went for.
pub(super) struct Errand(HashMap<PathBuf, bool>);

impl Errand {
    pub fn is_for_file(&self, path: &Path) -> bool {
        path.ancestors().find_map(|above| self.0.get(above).copied()).unwrap_or_default()
    }

    /// What there is to do in that place: all of it, or only some of what is inside.
    pub fn at<'a>(&'a self, path: &'a Path) -> Vec<&'a Path> {
        if self.is_for_file(path) {
            return vec![path];
        }
        let inside = self.0.iter().filter(|(other, yes)| **yes && other.starts_with(path));
        inside.map(|(other, _)| other.as_path()).collect()
    }

    /// Whether there may be something to do inside.
    pub fn is_for_folder(&self, path: &Path) -> bool {
        self.is_for_file(path) || self.0.iter().any(|(other, &yes)| yes && other.starts_with(path))
    }
}

impl Unwanted {
    /// Takes a file or a folder out. If it is being copied, what there is of it at the destination
    /// is deleted. `false` if it is too late for that.
    pub fn take_out(&self, path: &Path) -> bool {
        self.say(path, true)
    }

    /// Puts it back. If its turn had gone by, it is copied at the end. `false` if it is too late.
    pub fn put_back(&self, path: &Path) -> bool {
        self.say(path, false)
    }

    pub fn is_out(&self, path: &Path) -> bool {
        self.any.load(Ordering::SeqCst) && self.inside().said.is_out(path)
    }

    /// How many things were taken out of that folder.
    pub fn count_inside(&self, folder: &Path) -> usize {
        if !self.any.load(Ordering::SeqCst) {
            return 0;
        }
        let inside = self.inside();
        let out = inside
            .said
            .0
            .iter()
            .filter(|(path, is_out)| **is_out && *path != folder && path.starts_with(folder));
        out.count()
    }

    /// Whether it is too late to change anything.
    pub fn is_over(&self) -> bool {
        self.inside().is_over
    }

    /// Whether there is something that no journal knows yet.
    pub(crate) fn has_news(&self) -> bool {
        !self.inside().unwritten.is_empty()
    }

    /// Whether that file is already at the destination.
    pub fn has_arrived(&self, file: &Path) -> bool {
        self.ledger().has_arrived(file)
    }

    /// What was found so far inside that folder.
    pub fn tally(&self, folder: &Path) -> Tally {
        self.ledger().tally(folder)
    }

    pub(super) fn ledger(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was taken out, in order. What was put back inside is not told.
    pub fn list(&self) -> Vec<PathBuf> {
        let inside = self.inside();
        let out = inside.said.0.iter().filter(|(_, is_out)| **is_out);
        let mut list: Vec<_> = out.map(|(path, _)| path.clone()).collect();
        list.sort();
        list
    }

    fn say(&self, path: &Path, is_out: bool) -> bool {
        let mut inside = self.inside();
        // The whole copy is not something inside of it: for that, it is stopped.
        if inside.is_over || path.as_os_str().is_empty() {
            return false;
        }
        inside.said.say(path, is_out);
        if is_out {
            inside.back.retain(|other| !other.starts_with(path));
        } else {
            inside.back.insert(path.to_owned());
        }
        inside.unwritten.push((path.to_owned(), is_out));
        inside.write();
        self.any.store(true, Ordering::SeqCst);
        true
    }

    /// Whether only a part of that folder is out.
    pub(super) fn is_split(&self, path: &Path) -> bool {
        self.any.load(Ordering::SeqCst) && self.inside().said.has_inside(path)
    }

    /// Whether the person asked for this one after having taken it out.
    pub(super) fn is_back(&self, path: &Path) -> bool {
        self.any.load(Ordering::SeqCst) && {
            let inside = self.inside();
            path.ancestors().any(|above| inside.back.contains(above))
        }
    }

    /// Its turn came and it was not copied, because it was out at that moment.
    pub(super) fn pass(&self, path: &Path) {
        self.inside().passed.insert(path.to_owned());
    }

    /// What was put back after its turn. `None` if there is nothing, and then it is too late to
    /// change anything else.
    pub(super) fn errand(&self) -> Option<Errand> {
        let mut guard = self.inside();
        let inside = &mut *guard;
        let mut errand = HashMap::new();
        let said = &inside.said;
        inside.passed.retain(|path| {
            let is_out = said.is_out(path);
            if !is_out {
                errand.insert(path.clone(), true);
            }
            is_out
        });
        // Out of a folder that nobody entered, only a part may be wanted.
        let parts = said.0.iter().filter(|(path, is_out)| {
            !**is_out && path.ancestors().any(|above| inside.passed.contains(above))
        });
        let parts: Vec<_> = parts.map(|(path, _)| path.clone()).collect();
        for part in parts {
            if inside.fetched.insert(part.clone()) {
                errand.insert(part, true);
            }
        }
        if errand.is_empty() {
            inside.end();
            return None;
        }
        for path in &inside.fetched {
            errand.entry(path.clone()).or_insert(false);
        }
        Some(Errand(errand))
    }

    /// From now on this is written down in that journal, which tells what was said other times.
    pub(crate) fn open(&self, journal: &Journal) {
        let mut inside = self.inside();
        let mut said = journal.said().clone();
        for (path, is_out) in &inside.unwritten {
            said.say(path, *is_out);
        }
        inside.said = said;
        inside.notes = Some(journal.notes());
        inside.is_over = false;
        inside.passed.clear();
        inside.fetched.clear();
        *self.ledger() = Ledger::default();
        inside.write();
        self.any.store(!inside.said.0.is_empty(), Ordering::SeqCst);
    }

    /// Nothing changes anymore.
    pub(crate) fn close(&self) {
        self.inside().end();
    }

    /// There will be another run, and until then it can change.
    pub(crate) fn rest(&self) {
        let mut inside = self.inside();
        inside.end();
        inside.is_over = false;
    }

    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.inside.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Inside {
    fn end(&mut self) {
        self.is_over = true;
        self.notes = None;
    }

    fn write(&mut self) {
        if let Some(notes) = &self.notes {
            for (path, is_out) in self.unwritten.drain(..) {
                notes.said(&path, is_out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(errand: &Errand) -> Vec<String> {
        let wanted = errand.0.iter().filter(|(_, yes)| **yes);
        let mut paths: Vec<_> = wanted.map(|(path, _)| path.display().to_string()).collect();
        paths.sort();
        paths
    }

    #[test]
    fn the_closest_one_decides() {
        let unwanted = Unwanted::default();
        let out = |path: &str| unwanted.is_out(Path::new(path));
        assert!(!out("a/b"));
        assert!(unwanted.take_out(Path::new("a")));
        assert!(out("a") && out("a/b/c") && !out("ab"));
        assert!(unwanted.put_back(Path::new("a/b")));
        assert!(out("a/x") && !out("a/b") && !out("a/b/c"));
        assert!(unwanted.is_split(Path::new("a")) && !unwanted.is_split(Path::new("a/b")));
        assert!(unwanted.is_back(Path::new("a/b/c")) && !unwanted.is_back(Path::new("a/x")));
        // What is said about a folder forgets what was said inside.
        assert!(unwanted.take_out(Path::new("a")));
        assert!(out("a/b") && !unwanted.is_split(Path::new("a")));
        assert!(!unwanted.is_back(Path::new("a/b/c")));
        assert_eq!(unwanted.list(), [Path::new("a")]);
        assert!(!unwanted.take_out(Path::new("")));
    }

    #[test]
    fn somebody_goes_back_once_for_what_was_put_back() {
        let unwanted = Unwanted::default();
        let [folder, part, file] = ["folder", "folder/part", "file"].map(Path::new);
        for path in [folder, file] {
            unwanted.take_out(path);
            unwanted.pass(path);
        }
        unwanted.put_back(part);
        unwanted.put_back(file);
        let errand = unwanted.errand().unwrap();
        assert_eq!(paths(&errand).len(), 2);
        assert!(errand.is_for_file(file) && errand.is_for_file(&part.join("x")));
        assert!(errand.is_for_folder(folder) && !errand.is_for_file(&folder.join("x")));
        assert_eq!(errand.at(folder), [part]);
        assert_eq!(errand.at(&part.join("x")), [part.join("x")]);
        // The rest of the folder comes later, without what already arrived.
        unwanted.put_back(folder);
        let errand = unwanted.errand().unwrap();
        assert!(errand.is_for_file(&folder.join("x")) && !errand.is_for_file(&part.join("x")));
        assert!(!errand.is_for_file(file));
        assert!(unwanted.errand().is_none());
        assert!(!unwanted.take_out(file) && !unwanted.put_back(file), "it is too late");
        unwanted.rest();
        assert!(unwanted.take_out(file));
    }
}
