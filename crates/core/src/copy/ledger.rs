//! What is known of each file and each folder while they are copied, for whoever shows them in a
//! list. It takes a few bytes for each one, and nobody reads the drives again for it.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

/// What was found inside a folder so far, without what was taken out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub files: u64,
    pub bytes: u64,
    /// How many of them are at the destination.
    pub arrived: u64,
}

/// Paths go from the root of the copy. Only a number of each one is kept.
#[derive(Default)]
pub(super) struct Ledger {
    folders: HashMap<u64, Tally>,
    arrived: HashSet<u64>,
}

fn number(path: &Path) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish()
}

impl Ledger {
    pub fn found(&mut self, file: &Path, bytes: u64) {
        self.each_folder(file, |tally| {
            tally.files += 1;
            tally.bytes += bytes;
        });
    }

    /// It is not going to be copied after all.
    pub fn not_found(&mut self, file: &Path, bytes: u64) {
        self.each_folder(file, |tally| {
            tally.files = tally.files.saturating_sub(1);
            tally.bytes = tally.bytes.saturating_sub(bytes);
        });
    }

    pub fn arrived(&mut self, file: &Path) {
        if self.arrived.insert(number(file)) {
            self.each_folder(file, |tally| tally.arrived += 1);
        }
    }

    pub fn has_arrived(&self, file: &Path) -> bool {
        self.arrived.contains(&number(file))
    }

    pub fn tally(&self, folder: &Path) -> Tally {
        self.folders.get(&number(folder)).copied().unwrap_or_default()
    }

    fn each_folder(&mut self, file: &Path, change: impl Fn(&mut Tally)) {
        for folder in file.ancestors().skip(1) {
            change(self.folders.entry(number(folder)).or_default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_folder_above_knows_what_is_inside() {
        let mut ledger = Ledger::default();
        let [one, two, loose] = ["a/b/one", "a/two", "loose"].map(Path::new);
        for (file, bytes) in [(one, 10), (two, 5), (loose, 1)] {
            ledger.found(file, bytes);
        }
        ledger.arrived(one);
        ledger.arrived(one);
        let tally = |ledger: &Ledger, folder: &str| {
            let Tally { files, bytes, arrived } = ledger.tally(Path::new(folder));
            (files, bytes, arrived)
        };
        assert_eq!(tally(&ledger, ""), (3, 16, 1));
        assert_eq!(tally(&ledger, "a"), (2, 15, 1));
        assert_eq!(tally(&ledger, "a/b"), (1, 10, 1));
        assert!(ledger.has_arrived(one) && !ledger.has_arrived(two));
        ledger.not_found(two, 5);
        assert_eq!(tally(&ledger, "a"), (1, 10, 1));
        assert_eq!(tally(&ledger, "nowhere"), (0, 0, 0));
    }
}
