//! The files of a copy, so that the person can take some out.
//!
//! Folders are read only when somebody opens them, in another thread, and nothing is kept of the
//! rest: the list costs nothing to whoever does not look at it.

use fiu_core::copy::Unwanted;
use fiu_core::volume::Place;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::UI::Shell::StrCmpLogicalW;
use windows::core::PCWSTR;

/// How many are shown at once.
pub const ROWS: usize = 8;
/// Out of one folder, or of one search. Nobody goes through more with the mouse.
const MOST: usize = 20_000;
/// Two clicks closer than this are one double click.
const DOUBLE: Duration = Duration::from_millis(500);

/// Where the files are.
#[derive(Clone, Debug)]
pub enum Root {
    Path(PathBuf),
    /// Its letter may have changed.
    Place(Box<Place>),
}

impl Root {
    fn find(&self) -> Option<PathBuf> {
        match self {
            Self::Path(path) => Some(path.clone()),
            Self::Place(place) => place.find(),
        }
    }

    /// By the name that Windows gives to the drive. What is missing of the path does not matter.
    pub fn real(&self) -> Option<PathBuf> {
        match self {
            Self::Path(path) => Place::of(path).ok()?.find(),
            Self::Place(place) => place.find(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    /// From the root of the copy.
    path: PathBuf,
    is_folder: bool,
    size: u64,
}

/// What there is to show of one folder, or of a search.
#[derive(Clone, Debug, Default)]
struct Shelf {
    entries: Vec<Entry>,
    state: Reading,
    /// There were too many.
    has_more: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reading {
    #[default]
    Going,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    Reading,
    /// It could not be read.
    Failed,
    Empty,
    NotFound,
    /// There are more than fit in a list.
    More,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Item { path: PathBuf, depth: usize, is_folder: bool, is_open: bool, size: u64 },
    Note { note: Note, depth: usize },
}

impl Row {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Item { path, .. } => Some(path),
            Self::Note { .. } => None,
        }
    }
}

/// Some keys that change what a click means.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keys {
    pub control: bool,
    pub shift: bool,
}

/// How the keyboard goes through the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    By(isize),
    First,
    Last,
}

/// What a thread read: of which folder, or of which search, and whether that was all.
enum News {
    Folder(PathBuf, Shelf),
    Search(u64, Shelf),
}

pub struct List {
    root: Root,
    only: Option<Vec<OsString>>,
    pub unwanted: Arc<Unwanted>,
    /// Whether the copy already went through every folder.
    pub all_found: bool,
    shelves: HashMap<PathBuf, Shelf>,
    open: HashSet<PathBuf>,
    pub rows: Vec<Row>,
    /// The first one on the screen.
    pub first: usize,
    chosen: HashSet<PathBuf>,
    /// How many of the chosen ones can be taken out.
    pub ready: usize,
    /// Where the last click was, and from where Shift counts.
    last: Option<PathBuf>,
    anchor: Option<PathBuf>,
    clicked: Option<(PathBuf, Instant)>,
    pub query: String,
    /// Whether what is typed goes to the search.
    pub is_typing: bool,
    search: Option<Search>,
    searches: u64,
    tell: Sender<News>,
    hear: Receiver<News>,
    /// How many threads are reading.
    readers: usize,
    /// Where in the scroll bar the mouse took it from.
    grabbed: Option<f32>,
}

struct Search {
    number: u64,
    stop: Arc<AtomicBool>,
    found: Shelf,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl List {
    pub fn new(root: Root, only: Option<Vec<OsString>>, unwanted: Arc<Unwanted>) -> Self {
        let (tell, hear) = channel();
        Self {
            root,
            only,
            unwanted,
            all_found: false,
            shelves: HashMap::new(),
            open: HashSet::new(),
            rows: Vec::new(),
            first: 0,
            chosen: HashSet::new(),
            ready: 0,
            last: None,
            anchor: None,
            clicked: None,
            query: String::new(),
            is_typing: false,
            search: None,
            searches: 0,
            tell,
            hear,
            readers: 0,
            grabbed: None,
        }
    }

    /// Somebody is looking at it.
    pub fn show(&mut self) {
        self.read(Path::new(""));
        self.arrange();
    }

    pub fn is_reading(&self) -> bool {
        self.readers > 0
    }

    /// Takes in what the threads read. Whether there was anything.
    pub fn hear(&mut self) -> bool {
        let mut is_new = false;
        loop {
            match self.hear.try_recv() {
                Ok(News::Folder(folder, shelf)) => {
                    self.readers -= 1;
                    let is_top = folder.as_os_str().is_empty();
                    self.shelves.insert(folder, shelf);
                    if let Some(only) = self.only_one().filter(|_| is_top).map(Path::to_owned) {
                        // Whoever copies one folder wants to see what is inside.
                        self.read(&only);
                        self.open.insert(only);
                    }
                }
                Ok(News::Search(number, shelf)) => {
                    self.readers -= usize::from(shelf.state != Reading::Going);
                    // Somebody may already be looking for something else.
                    if let Some(search) = self.search.as_mut().filter(|it| it.number == number) {
                        search.found = shelf;
                    }
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
            is_new = true;
        }
        if is_new {
            self.arrange();
        }
        is_new
    }

    /// The only thing that is copied, if it is a folder.
    fn only_one(&self) -> Option<&Path> {
        match &self.shelves.get(Path::new(""))?.entries[..] {
            [Entry { path, is_folder: true, .. }] => Some(path),
            _ => None,
        }
    }

    fn read(&mut self, folder: &Path) {
        if self.shelves.get(folder).is_some_and(|shelf| shelf.state != Reading::Failed) {
            return;
        }
        self.shelves.insert(folder.to_owned(), Shelf::default());
        self.readers += 1;
        let (tell, root, folder) = (self.tell.clone(), self.root.clone(), folder.to_owned());
        let only = self.only.clone().filter(|_| folder.as_os_str().is_empty());
        thread::spawn(move || {
            let shelf = match root.find().map(|root| read(&root, &folder, only.as_deref())) {
                Some(Ok(shelf)) => shelf,
                _ => Shelf { state: Reading::Failed, ..Shelf::default() },
            };
            // If nobody listens anymore, it does not matter.
            let _ = tell.send(News::Folder(folder, shelf));
        });
    }

    /// Looks for what was typed, in everything that is going to be copied.
    pub fn seek(&mut self, query: String) {
        self.query = query;
        // The one before ends on its own.
        self.search = None;
        self.first = 0;
        let wanted = self.query.trim().to_lowercase();
        if !wanted.is_empty() {
            self.searches += 1;
            let (number, stop) = (self.searches, Arc::new(AtomicBool::new(false)));
            self.search = Some(Search { number, stop: Arc::clone(&stop), found: Shelf::default() });
            self.readers += 1;
            let (tell, root, only) = (self.tell.clone(), self.root.clone(), self.only.clone());
            thread::spawn(move || {
                let mut found = Shelf::default();
                let start = Instant::now();
                let mut told = start;
                if let Some(root) = root.find() {
                    look_for(&root, only.as_deref(), &wanted, &stop, &mut found, &mut |found| {
                        // The first ones are shown while it looks for more.
                        if told.elapsed() > Duration::from_millis(200) {
                            told = Instant::now();
                            let _ = tell.send(News::Search(number, found.clone()));
                        }
                    });
                    found.state = Reading::Done;
                } else {
                    found.state = Reading::Failed;
                }
                let _ = tell.send(News::Search(number, found));
            });
        }
        self.arrange();
    }

    /// Everything that is unfolded, one after the other.
    fn arrange(&mut self) {
        let mut rows = Vec::new();
        if let Some(search) = &self.search {
            let items = search.found.entries.iter().map(|entry| self.item(entry, 0));
            rows.extend(items);
            let none = if rows.is_empty() { Note::NotFound } else { Note::More };
            rows.extend(note(&search.found, none).map(|note| Row::Note { note, depth: 0 }));
        } else {
            self.unfold(Path::new(""), 0, &mut rows);
        }
        self.rows = rows;
        self.scroll(0);
    }

    fn unfold(&self, folder: &Path, depth: usize, rows: &mut Vec<Row>) {
        let Some(shelf) = self.shelves.get(folder) else { return };
        for entry in &shelf.entries {
            rows.push(self.item(entry, depth));
            if entry.is_folder && self.open.contains(&entry.path) {
                self.unfold(&entry.path, depth + 1, rows);
            }
        }
        let none = if shelf.entries.is_empty() { Note::Empty } else { Note::More };
        rows.extend(note(shelf, none).map(|note| Row::Note { note, depth }));
    }

    fn item(&self, entry: &Entry, depth: usize) -> Row {
        let Entry { path, is_folder, size } = entry.clone();
        let is_open = self.search.is_none() && self.open.contains(&path);
        Row::Item { path, depth, is_folder, is_open, size }
    }

    /// Opens a folder, or closes it.
    pub fn fold(&mut self, index: usize) {
        let Some(Row::Item { path, is_folder: true, .. }) = self.rows.get(index) else { return };
        let path = path.clone();
        if self.search.is_some() {
            // From a search it goes to where that folder is.
            self.reveal(&path);
        } else if !self.open.remove(&path) {
            self.read(&path);
            self.open.insert(path);
        }
        self.arrange();
    }

    fn reveal(&mut self, path: &Path) {
        self.seek(String::new());
        self.is_typing = false;
        let folders: Vec<_> = path.ancestors().map(Path::to_owned).collect();
        for folder in folders {
            self.read(&folder);
            self.open.insert(folder);
        }
        self.choose([path.to_owned()]);
    }

    fn choose(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.chosen = paths.into_iter().collect();
        self.count();
    }

    /// It changes by itself as files arrive.
    pub fn count(&mut self) {
        self.ready = self.going().len();
    }

    pub fn is_chosen(&self, path: &Path) -> bool {
        self.chosen.contains(path)
    }

    fn place_of(&self, path: Option<&PathBuf>) -> Option<usize> {
        let path = path?;
        self.rows.iter().position(|row| row.path() == Some(path))
    }

    /// As in the Explorer: one, one more with Ctrl, or all of them up to there with Shift.
    pub fn click(&mut self, index: usize, keys: Keys, at: Instant) {
        self.is_typing = false;
        let Some(path) = self.rows.get(index).and_then(Row::path).map(Path::to_owned) else {
            return;
        };
        let is_double = self
            .clicked
            .take()
            .is_some_and(|(other, before)| other == path && at.duration_since(before) < DOUBLE);
        if is_double && !keys.control && !keys.shift {
            return self.fold(index);
        }
        self.clicked = Some((path.clone(), at));
        if keys.shift {
            self.choose_up_to(index);
        } else if keys.control {
            if !self.chosen.remove(&path) {
                self.chosen.insert(path.clone());
            }
            self.anchor = Some(path.clone());
            self.count();
        } else {
            self.choose([path.clone()]);
            self.anchor = Some(path.clone());
        }
        self.last = Some(path);
    }

    fn choose_up_to(&mut self, index: usize) {
        let from = self.place_of(self.anchor.as_ref()).unwrap_or(index);
        let paths = self.rows[from.min(index)..=from.max(index)].iter().filter_map(Row::path);
        self.choose(paths.map(Path::to_owned).collect::<Vec<_>>());
    }

    pub fn choose_all(&mut self) {
        let all = self.rows.iter().filter_map(Row::path).map(Path::to_owned);
        self.choose(all.collect::<Vec<_>>());
    }

    /// Up and down with the keyboard.
    pub fn step(&mut self, step: Step, keys: Keys) {
        let end = self.rows.len().saturating_sub(1);
        let now = self.place_of(self.last.as_ref());
        let next = match (step, now) {
            (Step::First, _) => 0,
            (Step::Last, _) => end,
            (Step::By(_), None) => self.first,
            (Step::By(by), Some(now)) => now.saturating_add_signed(by).min(end),
        };
        let Some(path) = self.rows.get(next).and_then(Row::path).map(Path::to_owned) else {
            return;
        };
        if keys.shift {
            self.choose_up_to(next);
        } else {
            self.choose([path.clone()]);
            self.anchor = Some(path.clone());
        }
        self.last = Some(path);
        self.first = self.first.clamp((next + 1).saturating_sub(ROWS), next);
    }

    /// Opens or closes the folder where the keyboard is.
    pub fn open_or_close(&mut self, open: bool) {
        let Some(index) = self.place_of(self.last.as_ref()) else { return };
        if matches!(&self.rows[index], Row::Item { is_open, .. } if *is_open != open) {
            self.fold(index);
        }
    }

    pub fn scroll(&mut self, rows: isize) {
        let last = self.rows.len().saturating_sub(ROWS);
        self.first = self.first.saturating_add_signed(rows).min(last);
    }

    /// What part of the list is on the screen, and where it begins, from 0 to 1. `None` if all of it
    /// fits.
    pub fn window(&self) -> Option<(f32, f32)> {
        let all = self.rows.len();
        (all > ROWS).then(|| {
            // It has to be big enough to take it with the mouse.
            let size = (ROWS as f32 / all as f32).max(0.12);
            (size, (1.0 - size) * self.first as f32 / (all - ROWS) as f32)
        })
    }

    /// The mouse is on the scroll bar, at that part of it. `begins` when it was just pressed.
    pub fn drag(&mut self, at: f32, begins: bool) {
        let Some((size, start)) = self.window() else { return };
        if begins {
            let inside = (start..start + size).contains(&at);
            self.grabbed = Some(if inside { at - start } else { size / 2.0 });
        }
        let Some(grabbed) = self.grabbed else { return };
        let part = ((at - grabbed) / (1.0 - size)).clamp(0.0, 1.0);
        self.first = (part * (self.rows.len() - ROWS) as f32).round() as usize;
    }

    /// Whether it can still be taken out.
    pub fn can_go(&self, row: &Row) -> bool {
        let Row::Item { path, is_folder, .. } = row else { return false };
        // Without the only thing there is, there is no copy: for that, it is stopped.
        self.only_one() != Some(path)
            && !self.unwanted.is_over()
            && !self.unwanted.is_out(path)
            && !self.is_there(path, *is_folder)
    }

    /// Whether it is at the destination, with everything it has inside.
    pub fn is_there(&self, path: &Path, is_folder: bool) -> bool {
        if !is_folder {
            return self.unwanted.has_arrived(path);
        }
        let tally = self.unwanted.tally(path);
        // Until then there may be more than what was found.
        self.all_found && tally.files > 0 && tally.arrived >= tally.files
    }

    pub fn take_out(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index).filter(|row| self.can_go(row))
            && let Some(path) = row.path()
        {
            self.unwanted.take_out(path);
            self.chosen.remove(path);
            self.count();
        }
    }

    pub fn put_back(&mut self, index: usize) {
        if let Some(path) = self.rows.get(index).and_then(Row::path) {
            self.unwanted.put_back(path);
            self.count();
        }
    }

    /// The chosen ones that can still be taken out.
    pub fn going(&self) -> Vec<&Path> {
        if self.chosen.is_empty() {
            return Vec::new();
        }
        let chosen = self.rows.iter().filter(|row| {
            row.path().is_some_and(|path| self.chosen.contains(path)) && self.can_go(row)
        });
        chosen.filter_map(Row::path).collect()
    }

    pub fn take_out_chosen(&mut self) {
        for path in self.going().into_iter().map(Path::to_owned).collect::<Vec<_>>() {
            // One may have gone with its folder.
            if !self.unwanted.is_out(&path) {
                self.unwanted.take_out(&path);
            }
        }
        self.choose([]);
    }
}

/// What to say after the entries, if there is something.
fn note(shelf: &Shelf, none: Note) -> Option<Note> {
    match shelf.state {
        Reading::Going => Some(Note::Reading),
        Reading::Failed => Some(Note::Failed),
        Reading::Done => (shelf.entries.is_empty() || shelf.has_more).then_some(none),
    }
}

fn read(root: &Path, folder: &Path, only: Option<&[OsString]>) -> io::Result<Shelf> {
    let mut shelf = Shelf { state: Reading::Done, ..Shelf::default() };
    if let Some(only) = only {
        for name in only.iter().take(MOST) {
            // What is not there anymore is told by the copy.
            if let Ok(found) = fs::symlink_metadata(root.join(name)) {
                shelf.entries.push(entry(folder.join(name), &found));
            }
        }
        shelf.has_more = only.len() > MOST;
    } else {
        for found in fs::read_dir(root.join(folder))? {
            let found = found?;
            if is_of_windows(root, folder, &found.file_name()) {
                continue;
            }
            if shelf.entries.len() == MOST {
                shelf.has_more = true;
                break;
            }
            let path = folder.join(found.file_name());
            shelf.entries.push(entry(path, &found.metadata()?));
        }
    }
    sort(&mut shelf.entries);
    Ok(shelf)
}

fn entry(path: PathBuf, found: &fs::Metadata) -> Entry {
    Entry { path, is_folder: found.is_dir(), size: if found.is_dir() { 0 } else { found.len() } }
}

/// The recycle bin and so on, which are never copied.
fn is_of_windows(root: &Path, folder: &Path, name: &OsString) -> bool {
    let is_root = folder.as_os_str().is_empty() && root.parent().is_none();
    is_root
        && ["$RECYCLE.BIN", "System Volume Information"]
            .iter()
            .any(|own| name.eq_ignore_ascii_case(own))
}

/// As the Explorer does: folders first, and `photo 2` before `photo 10`.
fn sort(entries: &mut [Entry]) {
    entries.sort_by_cached_key(|entry| {
        let name = entry.path.file_name().unwrap_or_default();
        (!entry.is_folder, Name(name.encode_wide().chain([0]).collect()))
    });
}

#[derive(PartialEq, Eq)]
struct Name(Vec<u16>);

impl Ord for Name {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // SAFETY: both end in zero and live through the call.
        let order = unsafe { StrCmpLogicalW(PCWSTR(self.0.as_ptr()), PCWSTR(other.0.as_ptr())) };
        order.cmp(&0).then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for Name {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn look_for(
    root: &Path,
    only: Option<&[OsString]>,
    wanted: &str,
    stop: &AtomicBool,
    found: &mut Shelf,
    tell: &mut dyn FnMut(&Shelf),
) {
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let only = only.filter(|_| folder.as_os_str().is_empty());
        // What cannot be read is not found, and the copy tells about it.
        let Ok(shelf) = read(root, &folder, only) else { continue };
        for entry in shelf.entries {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
            let is_it = name.to_lowercase().contains(wanted);
            if entry.is_folder {
                folders.push(entry.path.clone());
            }
            if is_it {
                if found.entries.len() == MOST {
                    found.has_more = true;
                    return;
                }
                found.entries.push(entry);
            }
        }
        tell(found);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fiu_lab::folder::Folder;

    fn list(folder: &Folder, only: Option<Vec<OsString>>) -> List {
        List::new(Root::Path(folder.path().to_owned()), only, Arc::default())
    }

    #[track_caller]
    fn settle(list: &mut List) -> Vec<String> {
        let start = Instant::now();
        while list.is_reading() {
            assert!(start.elapsed() < Duration::from_secs(20), "it takes too long");
            thread::sleep(Duration::from_millis(2));
            list.hear();
        }
        let shown = list.rows.iter().map(|row| match row {
            Row::Item { path, depth, .. } => {
                let name = path.file_name().unwrap().to_string_lossy();
                format!("{}{name}", "  ".repeat(*depth))
            }
            Row::Note { note, depth } => format!("{}{note:?}", "  ".repeat(*depth)),
        });
        shown.collect()
    }

    fn sample() -> Folder {
        let folder = Folder::new();
        for name in ["trip/day 1", "bare"] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        for name in ["photo 10.jpg", "photo 2.jpg", "trip/map.pdf", "trip/day 1/photo 3.jpg"] {
            fs::write(folder.join(name), name).unwrap();
        }
        folder
    }

    #[test]
    fn folders_open_in_their_place_and_in_order() {
        let folder = sample();
        let mut list = list(&folder, None);
        list.show();
        let closed = ["bare", "trip", "photo 2.jpg", "photo 10.jpg"];
        assert_eq!(settle(&mut list), closed);
        list.fold(1);
        assert_eq!(list.rows[2], Row::Note { note: Note::Reading, depth: 1 });
        settle(&mut list);
        list.fold(2);
        list.fold(0);
        let open = settle(&mut list);
        let inside = ["bare", "  Empty", "trip", "  day 1", "    photo 3.jpg", "  map.pdf"];
        assert_eq!(open[..6], inside);
        list.fold(2);
        list.fold(0);
        assert_eq!(settle(&mut list), closed);
        // It was already read, and it opens at once.
        list.fold(1);
        assert_eq!(list.rows.len(), 7);
    }

    #[test]
    fn a_folder_on_its_own_is_already_open_and_does_not_go() {
        let folder = sample();
        let mut list = list(&folder, Some(vec!["trip".into()]));
        list.show();
        assert_eq!(settle(&mut list), ["trip", "  day 1", "  map.pdf"]);
        list.choose_all();
        assert_eq!(list.ready, 2);
        list.take_out(0);
        assert!(!list.unwanted.is_out(Path::new("trip")));
        list.take_out(1);
        assert_eq!(list.unwanted.list(), [Path::new(r"trip\day 1")]);
        list.fold(0);
        assert_eq!(list.rows.len(), 1);
    }

    #[test]
    fn only_what_was_asked_for_is_there_and_can_be_searched() {
        let folder = sample();
        let only = ["trip", "photo 2.jpg", "gone"].map(OsString::from).to_vec();
        let mut list = list(&folder, Some(only));
        list.show();
        assert_eq!(settle(&mut list), ["trip", "photo 2.jpg"]);
        list.seek("PHOTO".into());
        assert_eq!(settle(&mut list), ["photo 2.jpg", "photo 3.jpg"]);
        list.seek("day".into());
        assert_eq!(settle(&mut list), ["day 1"]);
        // A folder found that way is shown in its place.
        list.fold(0);
        assert_eq!(settle(&mut list)[..3], ["trip", "  day 1", "    photo 3.jpg"]);
        assert!(list.is_chosen(Path::new(r"trip\day 1")) && list.query.is_empty());
        list.seek("nothing like that".into());
        assert_eq!(settle(&mut list), ["NotFound"]);
        list.seek(" ".into());
        assert_eq!(settle(&mut list).len(), 5);
    }

    #[test]
    fn what_is_chosen_goes_and_can_come_back() {
        let folder = Folder::new();
        for number in 0..30 {
            fs::write(folder.join(&format!("{number}.txt")), "x").unwrap();
        }
        let mut list = list(&folder, None);
        list.show();
        settle(&mut list);
        let now = Instant::now();
        let (none, control) = (Keys::default(), Keys { control: true, shift: false });
        let shift = Keys { control: false, shift: true };
        list.click(3, none, now);
        list.click(6, shift, now);
        list.click(4, control, now);
        list.click(20, control, now);
        let going = list.going().into_iter().map(Path::to_owned).collect::<Vec<_>>();
        assert_eq!(going, ["3.txt", "5.txt", "6.txt", "20.txt"].map(PathBuf::from));
        list.take_out_chosen();
        assert_eq!(list.unwanted.count_inside(Path::new("")), 4);
        assert!(list.going().is_empty());
        list.put_back(5);
        list.take_out(7);
        assert!(!list.unwanted.is_out(Path::new("5.txt")));
        assert!(list.unwanted.is_out(Path::new("7.txt")));

        // The keyboard takes the list along.
        list.click(0, none, now);
        list.step(Step::By(ROWS as isize), none);
        assert_eq!(list.first, 1);
        list.step(Step::Last, shift);
        assert_eq!((list.first, list.going().len()), (30 - ROWS, 22 - 1));
        list.step(Step::First, none);
        assert_eq!((list.first, list.going().len()), (0, 1));
        list.scroll(-3);
        list.scroll(1000);
        assert_eq!(list.first, 30 - ROWS);
        let (size, start) = list.window().unwrap();
        assert!((size + start - 1.0).abs() < 0.001);
        // Taken by the middle and up to the beginning.
        list.drag(start + size / 2.0, true);
        assert_eq!(list.first, 30 - ROWS);
        list.drag(0.0, false);
        assert_eq!(list.first, 0);
    }

    #[test]
    fn a_folder_that_cannot_be_read_says_so() {
        let folder = Folder::new();
        let root = Root::Path(folder.join("nowhere"));
        let mut list = List::new(root, None, Arc::default());
        list.show();
        assert_eq!(settle(&mut list), ["Failed"]);
        list.take_out(0);
        list.click(0, Keys::default(), Instant::now());
        list.step(Step::Last, Keys::default());
        assert!(list.going().is_empty());
    }
}
