//! What a copy has already done, on the computer's own drive, so that it can be picked up later.
//!
//! The journal is a help and not an authority. It only saves reading again what is known to be
//! fine: whatever is missing, damaged or in doubt gets compared again byte by byte. That is why it
//! can be written without waiting for the drive after every file.
//!
//! It is a header and a list of records that only grows. Each one has its length and a checksum, so
//! what a power cut left halfway at the end is recognised and dropped.

use crate::copy::{Said, Verify};
use crate::list::Sum;
use crate::volume::{Place, Volume};
use crate::win32;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

/// The last byte is the version of the format.
const HEADER: [u8; 8] = *b"FiuJrnl\x01";
const SUM: usize = 8;
/// A longer record is garbage. The only one that can get long is an order with many names.
const LONGEST: usize = 64 << 20;

/// How often the journal itself is sent to the drive. Losing the end only means comparing again.
const FLUSH_EVERY: Duration = Duration::from_secs(5);

/// A drive may say that something is safe while it is still in its own memory. After an abrupt end,
/// what was published in the last moments is compared again.
const IN_DOUBT: u64 = 60;

/// Which file or folder it is, without keeping its whole path in memory.
type Key = [u8; 16];

fn key(relative: &Path) -> Key {
    let mut hasher = blake3::Hasher::new();
    for unit in relative.as_os_str().encode_wide() {
        hasher.update(&unit.to_le_bytes());
    }
    let mut key = Key::default();
    hasher.finalize_xof().fill(&mut key);
    key
}

/// What was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    pub source: Place,
    pub destination: Place,
    /// Only these, out of what is inside the source.
    pub only: Option<Vec<OsString>>,
    /// The originals go away once everything is safe at the destination.
    pub moves: bool,
    pub verify: Verify,
    pub jobs: usize,
    /// To leave a list with the SHA-256 of every file at the destination, once nothing is missing.
    pub sums: bool,
    /// Seconds since 1970.
    pub started: u64,
}

/// How a published file looked on both sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Done {
    size: u64,
    source_written: u64,
    written: u64,
    at: u64,
    compared: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Record {
    Order(Box<Order>),
    /// It was not there and we are about to create it, so its dates are ours to set.
    Folder(Key),
    File(Key, Done),
    /// The SHA-256 of the file in the record before.
    Sum(Key, Sum),
    /// The copy stopped in an orderly way: nothing before this is in doubt.
    Settled,
    /// Somebody chose to leave this one as it was.
    Skipped(Key),
    /// Somebody chose to keep both, and this is the name of the one that arrives.
    Kept(Key, OsString),
    /// Somebody took it out of the copy, or put it back.
    Said(PathBuf, bool),
    /// The temporary with this number is for this file, and it is worth keeping.
    Halfway(PathBuf, u64),
    /// The disk could not read this one. Next time it goes last.
    Troubled(Key),
    /// How far it was when it stopped.
    Reached(Reached),
    /// Everything had arrived, and it began to take the originals away.
    Leaving,
}

/// How far a copy was when it stopped, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reached {
    pub done: u64,
    /// Zero if it had not finished looking.
    pub total: u64,
    pub files: u64,
    /// Seconds since 1970.
    pub at: u64,
}

/// What somebody decided about a name that was taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Resolved {
    Skipped,
    Kept(OsString),
}

pub struct Journal {
    id: u64,
    order: Order,
    /// What earlier runs did. This one only adds to the file.
    folders: HashSet<Key>,
    files: HashMap<Key, Done>,
    sums: HashMap<Key, Sum>,
    resolved: HashMap<Key, Resolved>,
    said: Said,
    troubled: HashSet<Key>,
    /// The temporaries that earlier runs left, and that nobody has asked for yet.
    halfway: Mutex<HashMap<Key, (PathBuf, u64)>>,
    /// The last time that it stopped.
    reached: Option<Reached>,
    /// Files published after this moment are in doubt.
    doubt_from: u64,
    resumed: bool,
    leaving: bool,
    /// The number of the next one. Never one that an earlier run wrote down: even if that temporary
    /// is gone, whoever was halfway with it will look for it by its name.
    temporaries: AtomicU64,
    writer: Arc<Mutex<Writer>>,
}

/// A way to write down what the person says while a copy is running. While it exists, the journal
/// cannot be read again.
pub(crate) struct Notes(Arc<Mutex<Writer>>);

impl Notes {
    /// It goes to the drive at once. There is one of these for each time that somebody clicks.
    pub fn said(&self, path: &Path, is_out: bool) {
        let mut writer = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if writer.error.is_none() {
            let bytes = frame(&Record::Said(path.to_owned(), is_out));
            let result = writer.file.write_all(&bytes).and_then(|()| writer.file.sync_all());
            writer.error = result.err();
            writer.flushed = Instant::now();
        }
    }
}

struct Writer {
    file: File,
    flushed: Instant,
    preserve_doubt: bool,
    /// After the first error nothing else is written: a gap would hide what follows.
    error: Option<io::Error>,
}

impl Journal {
    pub fn create(folder: &Path, id: u64, order: Order) -> io::Result<Self> {
        let path = folder.join(name(id));
        let mut file = open(&path.with_extension("new"), true)?;
        // Until it has its final name, nobody will take it for a journal.
        let result = (|| {
            file.write_all(&HEADER)?;
            file.write_all(&frame(&Record::Order(Box::new(order.clone()))))?;
            file.sync_all()?;
            win32::rename_new(&file, &path)
        })();
        if let Err(error) = result {
            let _ = win32::delete(&file);
            return Err(error);
        }
        Ok(Self::new(id, order, file, None))
    }

    fn new(id: u64, order: Order, file: File, doubt_from: Option<u64>) -> Self {
        Self {
            id,
            order,
            folders: HashSet::new(),
            files: HashMap::new(),
            sums: HashMap::new(),
            resolved: HashMap::new(),
            said: Said::default(),
            troubled: HashSet::new(),
            halfway: Mutex::default(),
            reached: None,
            doubt_from: doubt_from.unwrap_or(u64::MAX),
            resumed: false,
            leaving: false,
            temporaries: AtomicU64::new(0),
            writer: Arc::new(Mutex::new(Writer {
                file,
                flushed: Instant::now(),
                preserve_doubt: doubt_from.is_some(),
                error: None,
            })),
        }
    }

    /// Picks one up. It fails with [`ErrorKind::ResourceBusy`] if another copy is using it.
    pub fn open(folder: &Path, id: u64) -> io::Result<Self> {
        Self::load(id, open(&folder.join(name(id)), false)?)
    }

    /// The same journal, knowing now what this run did too.
    pub(crate) fn reread(self) -> io::Result<Self> {
        let id = self.id;
        let writer = Arc::into_inner(self.writer).ok_or(ErrorKind::ResourceBusy)?;
        let writer = writer.into_inner().unwrap_or_else(PoisonError::into_inner);
        if let Some(error) = writer.error {
            return Err(error);
        }
        let mut file = writer.file;
        file.seek(SeekFrom::Start(0))?;
        Self::load(id, file)
    }

    fn load(id: u64, mut file: File) -> io::Result<Self> {
        let mut reader = BufReader::new(&mut file);
        let (mut order, mut end) = read_order(&mut reader)?;
        let (mut folders, mut files) = (HashSet::new(), HashMap::new());
        let mut sums = HashMap::new();
        let (mut resolved, mut halfway) = (HashMap::new(), HashMap::new());
        let (mut reached, mut leaving, mut troubled) = (None, false, HashSet::new());
        let mut said = Said::default();
        let (mut last, mut settled, mut free) = (0, true, 0);
        while let Some((record, bytes)) = read(&mut reader)? {
            match record {
                // Somebody asked for the same copy again, with other options.
                Record::Order(newer) => order = *newer,
                Record::Folder(key) => drop(folders.insert(key)),
                Record::File(key, done) => {
                    last = last.max(done.at);
                    settled = false;
                    halfway.remove(&key);
                    sums.remove(&key);
                    files.insert(key, done);
                }
                Record::Sum(key, sum) => drop(sums.insert(key, sum)),
                Record::Settled => settled = true,
                Record::Skipped(key) => drop(resolved.insert(key, Resolved::Skipped)),
                Record::Kept(key, name) => drop(resolved.insert(key, Resolved::Kept(name))),
                Record::Said(path, is_out) => said.say(&path, is_out),
                Record::Halfway(relative, number) => {
                    // If it had already arrived, somebody deleted it since then.
                    files.remove(&key(&relative));
                    free = free.max(number.saturating_add(1));
                    halfway.insert(key(&relative), (relative, number));
                }
                Record::Troubled(key) => drop(troubled.insert(key)),
                Record::Reached(how_far) => reached = Some(how_far),
                Record::Leaving => leaving = true,
            }
            end += bytes;
        }
        // Without what was left halfway, or the records that follow would never be found.
        file.set_len(end)?;
        file.seek(SeekFrom::Start(end))?;
        let doubt_from = (!settled).then(|| last.saturating_sub(IN_DOUBT));
        Ok(Self {
            folders,
            files,
            sums,
            resolved,
            said,
            troubled,
            halfway: Mutex::new(halfway),
            reached,
            resumed: true,
            leaving,
            temporaries: AtomicU64::new(free),
            ..Self::new(id, order, file, doubt_from)
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn order(&self) -> &Order {
        &self.order
    }

    /// Changes how the rest is copied.
    pub fn change(&mut self, verify: Verify, jobs: usize) {
        if (self.order.verify, self.order.jobs) != (verify, jobs) {
            (self.order.verify, self.order.jobs) = (verify, jobs);
            self.append(&Record::Order(Box::new(self.order.clone())));
        }
    }

    /// Whether to leave a list at the end.
    pub fn lists(&mut self, sums: bool) {
        if self.order.sums != sums {
            self.order.sums = sums;
            self.append(&Record::Order(Box::new(self.order.clone())));
        }
    }

    /// Whether this copy had already begun some other time.
    pub fn is_resumed(&self) -> bool {
        self.resumed
    }

    pub(crate) fn is_leaving(&self) -> bool {
        self.leaving
    }

    /// From now on, an original that is not there is one that already went.
    pub(crate) fn leave(&self) {
        self.append(&Record::Leaving);
        self.sync();
    }

    /// Every temporary of this copy starts with this, in this run and in all the others.
    pub(crate) fn prefix(&self) -> String {
        prefix(self.id)
    }

    pub(crate) fn next_temporary(&self) -> u64 {
        self.temporaries.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn reached(&self) -> Option<Reached> {
        self.reached
    }

    /// From now on this temporary is not garbage. It goes to the drive at once: if the power went out
    /// in a big file, nobody would know what that temporary was.
    pub(crate) fn began(&self, relative: &Path, number: u64) {
        self.append(&Record::Halfway(relative.to_owned(), number));
        self.sync();
    }

    fn sync(&self) {
        let mut writer = self.lock();
        if writer.error.is_none() {
            writer.error = writer.file.sync_all().err();
            writer.flushed = Instant::now();
        }
    }

    /// The temporary that an earlier run left of a file. It is only told once.
    pub(crate) fn take_halfway(&self, relative: &Path) -> Option<u64> {
        Some(self.halfways().remove(&key(relative))?.1)
    }

    /// Whether there may still be a use for a temporary, given its name and its folder, from the root
    /// of the copy. `None` if a file is copied on its own.
    ///
    /// What was never written down may have its number again, so in another folder that name may be
    /// garbage.
    pub(crate) fn may_need(&self, folder: Option<&Path>, name: &OsStr) -> bool {
        self.halfways().values().any(|(relative, number)| {
            relative.parent() == folder && *name == *self.temporary(*number)
        })
    }

    /// The ones that nobody asked for: where they are, from the root of the copy, and their number.
    pub(crate) fn unclaimed(&self) -> Vec<(PathBuf, u64)> {
        self.halfways().values().cloned().collect()
    }

    fn halfways(&self) -> MutexGuard<'_, HashMap<Key, (PathBuf, u64)>> {
        self.halfway.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn temporary(&self, number: u64) -> String {
        format!("{}{number:x}.tmp", self.prefix())
    }

    /// Whether we created it in an earlier run.
    pub(crate) fn knows_folder(&self, relative: &Path) -> bool {
        self.folders.contains(&key(relative))
    }

    /// Whether an earlier run left it done for sure, and both sides are as they were.
    pub(crate) fn is_done(&self, relative: &Path, source: &Metadata, there: &Metadata) -> bool {
        self.files.get(&key(relative)).is_some_and(|done| {
            // Windows had not necessarily written what was never compared.
            done.compared
                && done.at < self.doubt_from
                && [done.size, done.size] == [source.file_size(), there.file_size()]
                && done.source_written == source.last_write_time()
                && done.written == there.last_write_time()
        })
    }

    /// Whether an earlier run left it there, for sure or not.
    pub(crate) fn knows_file(&self, relative: &Path) -> bool {
        self.files.contains_key(&key(relative))
    }

    /// How big was the file that an earlier run published there.
    pub(crate) fn published(&self, relative: &Path) -> Option<u64> {
        self.files.get(&key(relative)).map(|done| done.size)
    }

    pub(crate) fn resolved(&self, relative: &Path) -> Option<Resolved> {
        self.resolved.get(&key(relative)).cloned()
    }

    /// What the person took out of this copy in earlier runs.
    pub(crate) fn said(&self) -> &Said {
        &self.said
    }

    pub(crate) fn notes(&self) -> Notes {
        Notes(Arc::clone(&self.writer))
    }

    /// Whether an earlier run found that the disk could not read it.
    pub(crate) fn is_troubled(&self, relative: &Path) -> bool {
        self.troubled.contains(&key(relative))
    }

    pub(crate) fn troubled(&self, relative: &Path) {
        self.append(&Record::Troubled(key(relative)));
    }

    pub(crate) fn skipped(&self, relative: &Path) {
        self.append(&Record::Skipped(key(relative)));
    }

    pub(crate) fn kept(&self, relative: &Path, name: &OsStr) {
        self.append(&Record::Kept(key(relative), name.to_owned()));
    }

    pub(crate) fn folder(&self, relative: &Path) {
        self.append(&Record::Folder(key(relative)));
    }

    pub(crate) fn file(
        &self,
        relative: &Path,
        source: &Metadata,
        there: &Metadata,
        compared: bool,
    ) {
        let done = Done {
            size: source.file_size(),
            source_written: source.last_write_time(),
            written: there.last_write_time(),
            at: now(),
            compared,
        };
        self.append(&Record::File(key(relative), done));
    }

    /// It goes right after its [`Self::file`].
    pub(crate) fn sum(&self, relative: &Path, sum: &Sum) {
        self.append(&Record::Sum(key(relative), *sum));
    }

    /// The sum of a file that an earlier run published. It is only good if that file [`Self::is_done`].
    pub(crate) fn sum_of(&self, relative: &Path) -> Option<Sum> {
        self.sums.get(&key(relative)).copied()
    }

    /// Writes down how far it was. With `sure`, it stopped in an orderly way and nothing is in doubt.
    pub fn settle(&self, reached: Reached, sure: bool) -> io::Result<()> {
        self.append(&Record::Reached(reached));
        if sure {
            self.append(&Record::Settled);
        }
        let mut writer = self.lock();
        match writer.error.take() {
            Some(error) => Err(error),
            None => writer.file.sync_all(),
        }
    }

    /// There is nothing left to pick up.
    pub fn remove(self) -> io::Result<()> {
        win32::delete(&self.lock().file)
    }

    /// A new file moves the last minute forward, and Settled ends it altogether. Before either
    /// can happen, remember which files still need a comparison, even across another interruption.
    /// An ordinary unchecked file record does that until a fresh comparison supersedes it.
    fn preserve_doubt(&self, file: &mut File) -> io::Result<()> {
        let mut out = io::BufWriter::new(file);
        for (&key, &done) in &self.files {
            if done.compared && done.at >= self.doubt_from {
                let unchecked = Done { compared: false, ..done };
                out.write_all(&frame(&Record::File(key, unchecked)))?;
            }
        }
        out.flush()
    }

    fn append(&self, record: &Record) {
        let bytes = frame(record);
        let mut writer = self.lock();
        if writer.error.is_some() {
            return;
        }
        if writer.preserve_doubt
            && matches!(record, Record::File(..) | Record::Reached(_) | Record::Settled)
        {
            if let Err(error) = self.preserve_doubt(&mut writer.file) {
                writer.error = Some(error);
                return;
            }
            writer.preserve_doubt = false;
        }
        let mut result = writer.file.write_all(&bytes);
        if result.is_ok() && writer.flushed.elapsed() > FLUSH_EVERY {
            result = writer.file.sync_all();
            writer.flushed = Instant::now();
        }
        writer.error = result.err();
    }

    fn lock(&self) -> MutexGuard<'_, Writer> {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a journal is about, even if a copy is using it, and how far it was if it stopped in an
/// orderly way.
pub fn peek(folder: &Path, id: u64) -> io::Result<(Order, Option<Reached>)> {
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(folder.join(name(id)))?;
    let order = read_order(&mut BufReader::new(&mut file))?.0;
    // It is the last thing that gets written, and it always takes the same. A journal can be long,
    // and this is asked every time the window opens.
    let length = |record| frame(&record).len() as i64;
    let last = length(Record::Reached(Reached::default()));
    let reached = [last, last + length(Record::Settled)].into_iter().find_map(|from_the_end| {
        file.seek(SeekFrom::End(-from_the_end)).ok()?;
        match read(&mut file).ok()?? {
            (Record::Reached(reached), _) => Some(reached),
            _ => None,
        }
    });
    Ok((order, reached))
}

/// The journals in a folder. If there is no folder, there are none.
pub fn list(folder: &Path) -> io::Result<Vec<u64>> {
    let entries = match folder.read_dir() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let id = entry?.file_name().to_str().and_then(|name| {
            let id = name.strip_suffix(".journal").filter(|id| id.len() == 16)?;
            u64::from_str_radix(id, 16).ok()
        });
        found.extend(id);
    }
    Ok(found)
}

fn name(id: u64) -> PathBuf {
    format!("{id:016x}.journal").into()
}

pub(crate) fn prefix(id: u64) -> String {
    format!("{}{id:016x}-", crate::copy::TEMPORARY_PREFIX)
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |time| time.as_secs())
}

/// Opens it so that no other copy can use it at the same time.
fn open(path: &Path, new: bool) -> io::Result<File> {
    let mut options = File::options();
    options.access_mode(GENERIC_READ | GENERIC_WRITE | DELETE).share_mode(FILE_SHARE_READ);
    // The standard library only checks this one to know that creating makes sense.
    options.write(true).create_new(new);
    options
        .open(path)
        .map_err(|e| if win32::is_busy(&e) { ErrorKind::ResourceBusy.into() } else { e })
}

fn sum(payload: &[u8]) -> [u8; SUM] {
    let mut sum = [0; SUM];
    blake3::Hasher::new().update(payload).finalize_xof().fill(&mut sum);
    sum
}

/// A record as it goes in the file: length, content and checksum.
fn frame(record: &Record) -> Vec<u8> {
    let mut bytes = vec![0; 4];
    let put = |bytes: &mut Vec<u8>, numbers: &[u64]| {
        numbers.iter().for_each(|number| bytes.extend(number.to_le_bytes()));
    };
    let put_text = |bytes: &mut Vec<u8>, text: &OsStr| {
        let units: Vec<u16> = text.encode_wide().collect();
        bytes.extend((units.len() as u32).to_le_bytes());
        units.iter().for_each(|unit| bytes.extend(unit.to_le_bytes()));
    };
    match record {
        Record::Order(order) => {
            bytes.push(b'O');
            let verify = u64::from(order.verify == Verify::Blake3);
            // An older version only knows the first bit, or the first two. It copies all the same.
            let how = verify | u64::from(order.moves) << 1 | u64::from(order.sums) << 2;
            put(&mut bytes, &[how, order.jobs as u64, order.started]);
            for place in [&order.source, &order.destination] {
                let volume = place.volume.as_ref();
                let numbers = volume.map_or([0, 0], |v| [u64::from(v.serial), v.capacity]);
                put(&mut bytes, &numbers);
                put_text(&mut bytes, volume.map_or(OsStr::new(""), |v| v.name.as_os_str()));
                for text in [place.path.as_os_str(), place.shown.as_os_str(), &place.label] {
                    put_text(&mut bytes, text);
                }
            }
            // Everything and nothing are not the same.
            put(&mut bytes, &[order.only.as_ref().map_or(0, |only| only.len() as u64 + 1)]);
            order.only.iter().flatten().for_each(|name| put_text(&mut bytes, name));
        }
        Record::Folder(key) => {
            bytes.push(b'D');
            bytes.extend(key);
        }
        Record::File(key, done) => {
            bytes.push(b'F');
            bytes.extend(key);
            let compared = u64::from(done.compared);
            put(&mut bytes, &[done.size, done.source_written, done.written, done.at, compared]);
        }
        Record::Sum(key, sum) => {
            bytes.push(b'#');
            bytes.extend(key);
            bytes.extend(sum);
        }
        Record::Settled => bytes.push(b'S'),
        Record::Leaving => bytes.push(b'L'),
        Record::Skipped(key) => {
            bytes.push(b'N');
            bytes.extend(key);
        }
        Record::Troubled(key) => {
            bytes.push(b'T');
            bytes.extend(key);
        }
        Record::Kept(key, name) => {
            bytes.push(b'K');
            bytes.extend(key);
            put_text(&mut bytes, name);
        }
        Record::Said(path, is_out) => {
            bytes.push(b'U');
            put(&mut bytes, &[u64::from(*is_out)]);
            put_text(&mut bytes, path.as_os_str());
        }
        Record::Halfway(relative, number) => {
            bytes.push(b'H');
            put(&mut bytes, &[*number]);
            put_text(&mut bytes, relative.as_os_str());
        }
        Record::Reached(Reached { done, total, files, at }) => {
            bytes.push(b'R');
            put(&mut bytes, &[*done, *total, *files, *at]);
        }
    }
    let length = (bytes.len() - 4) as u32;
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    bytes.extend(sum(&bytes[4..]));
    bytes
}

/// Takes pieces from the front of a record that already passed its checksum.
struct Pieces<'a>(&'a [u8]);

impl Pieces<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (piece, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*piece)
    }

    fn number(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }

    fn text(&mut self) -> Option<OsString> {
        let length = u32::from_le_bytes(self.take()?);
        let units: Option<Vec<u16>> =
            (0..length).map(|_| self.take().map(u16::from_le_bytes)).collect();
        Some(OsString::from_wide(&units?))
    }

    fn place(&mut self) -> Option<Place> {
        let (serial, capacity) = (self.number()? as u32, self.number()?);
        let name = PathBuf::from(self.text()?);
        let volume = (!name.as_os_str().is_empty()).then_some(Volume { name, serial, capacity });
        let (path, shown) = (self.text()?.into(), self.text()?.into());
        Some(Place { volume, path, shown, label: self.text()? })
    }

    fn record(&mut self) -> Option<Record> {
        let record = match self.take()? {
            [b'O'] => {
                let how = self.number()?;
                Record::Order(Box::new(Order {
                    moves: how & 2 != 0,
                    sums: how & 4 != 0,
                    verify: if how & 1 != 0 { Verify::Blake3 } else { Verify::None },
                    jobs: self.number()? as usize,
                    started: self.number()?,
                    source: self.place()?,
                    destination: self.place()?,
                    only: match self.number()? {
                        0 => None,
                        names => Some((1..names).map(|_| self.text()).collect::<Option<_>>()?),
                    },
                }))
            }
            [b'D'] => Record::Folder(self.take()?),
            [b'T'] => Record::Troubled(self.take()?),
            [b'F'] => {
                let key = self.take()?;
                let done = Done {
                    size: self.number()?,
                    source_written: self.number()?,
                    written: self.number()?,
                    at: self.number()?,
                    compared: self.number()? == 1,
                };
                Record::File(key, done)
            }
            [b'#'] => Record::Sum(self.take()?, self.take()?),
            [b'S'] => Record::Settled,
            [b'L'] => Record::Leaving,
            [b'N'] => Record::Skipped(self.take()?),
            [b'K'] => Record::Kept(self.take()?, self.text()?),
            [b'U'] => {
                let is_out = self.number()? == 1;
                Record::Said(self.text()?.into(), is_out)
            }
            [b'H'] => {
                let number = self.number()?;
                Record::Halfway(self.text()?.into(), number)
            }
            [b'R'] => Record::Reached(Reached {
                done: self.number()?,
                total: self.number()?,
                files: self.number()?,
                at: self.number()?,
            }),
            _ => return None,
        };
        self.0.is_empty().then_some(record)
    }
}

/// The next record and what it takes in the file. `None` at the end, or if what follows is not
/// whole.
fn read(from: &mut impl Read) -> io::Result<Option<(Record, u64)>> {
    let mut length = [0; 4];
    let mut fill = |buffer: &mut [u8]| match from.read_exact(buffer) {
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(false),
        result => result.map(|()| true),
    };
    if !fill(&mut length)? {
        return Ok(None);
    }
    let length = u32::from_le_bytes(length) as usize;
    if length > LONGEST {
        return Ok(None);
    }
    let mut bytes = vec![0; length + SUM];
    if !fill(&mut bytes)? {
        return Ok(None);
    }
    let (payload, sum_there) = bytes.split_at(length);
    if sum(payload) != sum_there {
        return Ok(None);
    }
    Ok(Pieces(payload).record().map(|record| (record, (4 + length + SUM) as u64)))
}

/// The header and the order, and how much they take.
fn read_order(from: &mut impl Read) -> io::Result<(Order, u64)> {
    let mut header = [0; HEADER.len()];
    from.read_exact(&mut header)?;
    if header != HEADER {
        let what = "it is not a journal, or it is from another version of Fiu";
        return Err(io::Error::new(ErrorKind::InvalidData, what));
    }
    match read(from)? {
        Some((Record::Order(order), bytes)) => Ok((*order, HEADER.len() as u64 + bytes)),
        _ => Err(io::Error::new(ErrorKind::InvalidData, "the journal is damaged")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, process};

    fn order() -> Order {
        let volume = Volume { name: r"\\?\Volume{1}\".into(), serial: 7, capacity: 1 << 40 };
        let source = Place {
            volume: Some(volume),
            path: "ñandú 夏".into(),
            // Half a character, which Windows allows in a name.
            shown: OsString::from_wide(&[0x45, 0x3A, 0x5C, 0xD83E]).into(),
            label: "USB".into(),
        };
        let network = PathBuf::from(r"\\?\UNC\server\folder\to");
        let destination =
            Place { volume: None, path: network.clone(), shown: network, label: "".into() };
        Order {
            source,
            destination,
            only: Some(vec!["one".into(), "".into()]),
            moves: true,
            verify: Verify::Blake3,
            jobs: 4,
            sums: true,
            started: now(),
        }
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = env::temp_dir().join(format!("fiu-journal-{}-{name}", process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn it_remembers_across_runs_and_disappears_at_the_end() {
        let folder = Folder::new("remembers");
        let journal = Journal::create(&folder.0, 9, order()).unwrap();
        assert!(!journal.is_resumed());
        fs::write(folder.0.join("sample"), "content").unwrap();
        let metadata = fs::metadata(folder.0.join("sample")).unwrap();
        journal.folder(Path::new("a"));
        journal.file(Path::new("a/compared"), &metadata, &metadata, true);
        journal.sum(Path::new("a/compared"), &[7; 32]);
        journal.file(Path::new("a/not"), &metadata, &metadata, false);
        assert_eq!(peek(&folder.0, 9).unwrap(), (journal.order().clone(), None));
        assert_eq!(Journal::open(&folder.0, 9).err().unwrap().kind(), ErrorKind::ResourceBusy);
        journal.skipped(Path::new("a/skipped"));
        journal.kept(Path::new("a/kept"), OsStr::new("kept (2)"));
        journal.began(Path::new("a/halfway"), 3);
        journal.began(Path::new("a/compared later"), 4);
        journal.file(Path::new("a/compared later"), &metadata, &metadata, true);
        let reached = Reached { done: 5, total: 7, files: 2, at: 11 };
        journal.settle(reached, true).unwrap();
        drop(journal);

        assert_eq!(list(&folder.0).unwrap(), [9]);
        let journal = Journal::open(&folder.0, 9).unwrap();
        assert!(journal.is_resumed());
        assert!(journal.knows_folder(Path::new("a")) && !journal.knows_folder(Path::new("b")));
        let is_done =
            |journal: &Journal, name| journal.is_done(Path::new(name), &metadata, &metadata);
        assert!(is_done(&journal, "a/compared"));
        assert_eq!(journal.sum_of(Path::new("a/compared")), Some([7; 32]));
        assert_eq!(journal.sum_of(Path::new("a/not")), None);
        assert_eq!(peek(&folder.0, 9).unwrap(), (journal.order().clone(), Some(reached)));
        assert_eq!(journal.unclaimed(), [(PathBuf::from("a/halfway"), 3)]);
        assert_eq!(journal.next_temporary(), 5, "nobody gets a name that somebody may look for");
        let may_need = |folder: Option<&str>, number| {
            let name = format!(".fiu-0000000000000009-{number}.tmp");
            journal.may_need(folder.map(Path::new), OsStr::new(&name))
        };
        assert!(may_need(Some("a"), 3) && !may_need(Some("a"), 4));
        assert!(!may_need(Some(""), 3) && !may_need(None, 3));
        assert_eq!(journal.take_halfway(Path::new("a/halfway")), Some(3));
        assert_eq!(journal.take_halfway(Path::new("a/halfway")), None);
        assert_eq!(journal.resolved(Path::new("a/skipped")), Some(Resolved::Skipped));
        let kept = Some(Resolved::Kept("kept (2)".into()));
        assert_eq!(journal.resolved(Path::new("a/kept")), kept);
        assert_eq!(journal.resolved(Path::new("a/compared")), None);
        assert!(!is_done(&journal, "a/not") && !is_done(&journal, "a/unknown"));
        // An abrupt end puts the last moments in doubt.
        journal.file(Path::new("late"), &metadata, &metadata, true);
        drop(journal);
        assert_eq!(peek(&folder.0, 9).unwrap().1, None);
        let journal = Journal::open(&folder.0, 9).unwrap();
        assert!(!is_done(&journal, "a/compared") && !is_done(&journal, "late"));
        // Compared again, it has no sum until somebody reads it.
        journal.file(Path::new("a/compared"), &metadata, &metadata, true);
        // Stopping immediately, before the first comparison, must keep that uncertainty.
        journal.settle(Reached::default(), true).unwrap();
        drop(journal);
        let journal = Journal::open(&folder.0, 9).unwrap();
        assert!(!is_done(&journal, "late"));
        assert_eq!(journal.sum_of(Path::new("a/compared")), None);
        journal.remove().unwrap();
        assert!(list(&folder.0).unwrap().is_empty());
    }

    #[test]
    fn stopping_a_retry_does_not_confirm_files_it_never_reached() {
        let folder = Folder::new("retry");
        let sample = folder.0.join("sample");
        fs::write(&sample, "content").unwrap();
        let metadata = fs::metadata(sample).unwrap();
        let pending = Path::new("pending");
        let checked = Path::new("checked");
        let is_done = |journal: &Journal, path| journal.is_done(path, &metadata, &metadata);

        let journal = Journal::create(&folder.0, 1, order()).unwrap();
        journal.file(pending, &metadata, &metadata, true);
        journal.file(checked, &metadata, &metadata, true);
        drop(journal); // Abrupt end.

        let retry = Journal::open(&folder.0, 1).unwrap();
        assert!(!is_done(&retry, pending));
        assert!(!is_done(&retry, checked));
        retry.file(checked, &metadata, &metadata, true);
        retry.settle(Reached::default(), true).unwrap(); // Cancelled before reaching the other file.
        drop(retry);

        let next = Journal::open(&folder.0, 1).unwrap();
        assert!(is_done(&next, checked));
        assert!(!is_done(&next, pending));
        drop(next);
        assert_eq!(peek(&folder.0, 1).unwrap().1, Some(Reached::default()));
    }

    #[test]
    fn another_abrupt_end_keeps_the_previous_minute_in_doubt() {
        let folder = Folder::new("twice");
        let sample = folder.0.join("sample");
        fs::write(&sample, "content").unwrap();
        let metadata = fs::metadata(sample).unwrap();
        let first = Path::new("first");
        let journal = Journal::create(&folder.0, 1, order()).unwrap();
        journal.file(first, &metadata, &metadata, true);
        drop(journal);

        let retry = Journal::open(&folder.0, 1).unwrap();
        let mut later = retry.files[&key(first)];
        later.at += IN_DOUBT + 1;
        retry.append(&Record::File(key(Path::new("later")), later));
        drop(retry);

        let next = Journal::open(&folder.0, 1).unwrap();
        assert!(!next.is_done(first, &metadata, &metadata));
    }

    #[test]
    fn whatever_is_damaged_is_dropped_and_the_rest_stays() {
        let folder = Folder::new("damaged");
        let journal = Journal::create(&folder.0, 1, order()).unwrap();
        let path = folder.0.join(name(1));
        let start = fs::metadata(&path).unwrap().len();
        journal.folder(Path::new("a"));
        journal.folder(Path::new("b"));
        drop(journal);
        let whole = fs::read(&path).unwrap();
        let one = (whole.len() as u64 - start) / 2;
        for cut in 0..whole.len() {
            fs::write(&path, &whole[..cut]).unwrap();
            let Ok(journal) = Journal::open(&folder.0, 1) else {
                assert!((cut as u64) < start, "{cut}");
                continue;
            };
            assert_eq!(journal.folders.len() as u64, (cut as u64 - start) / one);
            // What is added after a cut can be read.
            journal.folder(Path::new("c"));
            drop(journal);
            assert!(Journal::open(&folder.0, 1).unwrap().knows_folder(Path::new("c")), "{cut}");
        }
        for place in start as usize..whole.len() {
            let mut bytes = whole.clone();
            bytes[place] ^= 0x10;
            fs::write(&path, bytes).unwrap();
            let journal = Journal::open(&folder.0, 1).unwrap();
            let first = place as u64 >= start + one;
            assert_eq!(journal.knows_folder(Path::new("a")), first, "{place}");
            assert!(!journal.knows_folder(Path::new("b")));
        }
        // From another version: better not to touch it.
        let mut bytes = whole.clone();
        bytes[HEADER.len() - 1] += 1;
        fs::write(&path, &bytes).unwrap();
        assert!(Journal::open(&folder.0, 1).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}
