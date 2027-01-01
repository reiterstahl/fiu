//! A hard disk that fails on demand. Windows sees it as a real one: it speaks iSCSI, so everything
//! goes through the same drivers, with the same patience and the same retries, as with a disk whose
//! sectors are wearing out.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Range;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::FSCTL_DISMOUNT_VOLUME;

const SECTOR: usize = 512;
const NAME: &str = "iqn.2026-12.lab.fiu:failing";
/// The most that goes in one message.
const PIECE: usize = 64 << 10;

/// What happens when somebody reads or writes some sectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The disk says that it cannot read them, after trying for that long.
    Unreadable(Duration),
    /// It never answers, and nothing else is answered in the meantime, as with one that insists.
    Silent,
    /// It takes that long, and then it works.
    Slow(Duration),
    /// The same, but only to write: a cheap drive that already filled the fast part of its memory.
    SlowToWrite(Duration),
}

#[derive(Default)]
struct Image {
    data: Mutex<Vec<u8>>,
    faults: Mutex<BTreeMap<u64, (u64, Fault)>>,
    /// Everything is answered one by one, as in a disk with a single arm.
    arm: Mutex<()>,
    /// Whoever is silent waits here until the disk is healed or thrown away.
    healed: (Mutex<u64>, Condvar),
    is_over: AtomicBool,
    sessions: AtomicU32,
    hits: AtomicU64,
}

pub struct FailingDisk {
    image: Arc<Image>,
    port: u16,
    root: PathBuf,
}

fn powershell(script: &str) -> io::Result<String> {
    let script = format!(
        "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; $WarningPreference='SilentlyContinue'; {script}"
    );
    let out = Command::new("powershell").args(["-NoProfile", "-Command", &script]).output()?;
    if !out.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&out.stderr).into_owned()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

impl FailingDisk {
    /// `file_system` as Windows calls it: `NTFS`, `exFAT`.
    pub fn create(file_system: &str, megabytes: usize) -> io::Result<Self> {
        if std::env::var(crate::disk::PERMISSION).as_deref() != Ok("1") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "it needs FIU_LAB=1"));
        }
        let image =
            Arc::new(Image { data: Mutex::new(vec![0; megabytes << 20]), ..Default::default() });
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let served = Arc::clone(&image);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if served.is_over.load(Ordering::SeqCst) {
                    return;
                }
                let image = Arc::clone(&served);
                thread::spawn(move || {
                    if let Err(error) = Session::new(stream, image, port).and_then(Session::serve) {
                        eprintln!("failing disk: {error}");
                    }
                });
            }
        });
        let mut disk = Self { image, port, root: PathBuf::new() };
        let letter = powershell(&format!(
            "Start-Service MSiSCSI; \
             New-IscsiTargetPortal -TargetPortalAddress 127.0.0.1 -TargetPortalPortNumber {port} | Out-Null; \
             Connect-IscsiTarget -NodeAddress '{NAME}-{port}' -TargetPortalAddress 127.0.0.1 -TargetPortalPortNumber {port} | Out-Null; \
             for($i=0; $i -lt 100 -and !($d=Get-Disk | ? SerialNumber -match 'FIU{port}'); $i++){{ Start-Sleep -Milliseconds 100 }}; \
             if($d.IsOffline){{ $d | Set-Disk -IsOffline $false }}; if($d.IsReadOnly){{ $d | Set-Disk -IsReadOnly $false }}; \
             $d | Initialize-Disk -PartitionStyle MBR; \
             $p=$d | New-Partition -UseMaximumSize -AssignDriveLetter; \
             $p | Format-Volume -FileSystem {file_system} -NewFileSystemLabel FIUFAILS -Confirm:$false | Out-Null; \
             (Get-Partition -DiskNumber $d.Number | ? DriveLetter).DriveLetter"
        ))?;
        disk.root = PathBuf::from(format!("{letter}:\\"));
        Ok(disk)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Makes Windows forget what it remembers of the disk, so that reading goes to it.
    pub fn forget_what_was_read(&self) -> io::Result<()> {
        let letter = self.root.to_str().unwrap().trim_end_matches('\\');
        let volume = File::options().read(true).write(true).open(format!(r"\\.\{letter}"))?;
        volume.sync_all()?;
        let mut returned = 0;
        // SAFETY: this order takes and gives no data, and the handle is open.
        let result = unsafe {
            DeviceIoControl(
                volume.as_raw_handle(),
                FSCTL_DISMOUNT_VOLUME,
                ptr::null(),
                0,
                ptr::null_mut(),
                0,
                &mut returned,
                ptr::null_mut(),
            )
        };
        if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// From now on the sectors that hold this content fail. How many bytes of it are affected.
    pub fn fail_at(&self, content: &[u8], fault: Fault) -> usize {
        let data = self.image.data.lock().unwrap();
        let start = &content[..SECTOR.min(content.len())];
        let found = (0..data.len() / SECTOR).filter(|n| data[n * SECTOR..].starts_with(start));
        let mut faults = self.image.faults.lock().unwrap();
        let sectors = content.len().div_ceil(SECTOR) as u64;
        let found: Vec<_> =
            found.map(|sector| faults.insert(sector as u64, (sectors, fault))).collect();
        found.len() * content.len()
    }

    /// From now on, whatever is asked fails.
    pub fn fail_everywhere(&self, fault: Fault) {
        self.image.faults.lock().unwrap().insert(0, (u64::MAX, fault));
    }

    /// Every sector works again, and whoever was waiting gets an answer.
    pub fn heal(&self) {
        self.image.faults.lock().unwrap().clear();
        *self.image.healed.0.lock().unwrap() += 1;
        self.image.healed.1.notify_all();
    }

    /// How many times something that fails was asked for.
    pub fn hits(&self) -> u64 {
        self.image.hits.load(Ordering::SeqCst)
    }
}

impl Drop for FailingDisk {
    fn drop(&mut self) {
        self.heal();
        let port = self.port;
        let gone = powershell(&format!(
            "for($i=0; $i -lt 20; $i++){{ \
               try {{ Disconnect-IscsiTarget -NodeAddress '{NAME}-{port}' -Confirm:$false; break }} \
               catch {{ if($i -eq 19){{ throw }}; Start-Sleep -Milliseconds 250 }} }}; \
             iscsicli RemoveTargetPortal 127.0.0.1 {port} * | Out-Null; \
             exit 0"
        ));
        if let Err(error) = gone {
            eprintln!("the failing disk is still there: {error}");
        }
        self.image.is_over.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", port));
    }
}

impl Image {
    fn fault(&self, sectors: &Range<u64>) -> Option<(u64, Fault)> {
        let faults = self.faults.lock().unwrap();
        faults
            .iter()
            .find(|(start, (count, _))| **start < sectors.end && sectors.start < **start + count)
            .map(|(&start, &(_, fault))| (start.max(sectors.start), fault))
    }

    /// What the disk does before answering. The sector that cannot be read, if there is one.
    fn work(&self, sectors: &Range<u64>, writes: bool) -> Option<u64> {
        let (sector, fault) = self.fault(sectors)?;
        if matches!(fault, Fault::SlowToWrite(_)) && !writes {
            return None;
        }
        self.hits.fetch_add(1, Ordering::SeqCst);
        match fault {
            Fault::Unreadable(after) => {
                thread::sleep(after);
                Some(sector)
            }
            Fault::Slow(delay) | Fault::SlowToWrite(delay) => {
                thread::sleep(delay);
                None
            }
            Fault::Silent => {
                let healed = self.healed.0.lock().unwrap();
                let before = *healed;
                drop(self.healed.1.wait_while(healed, |now| *now == before));
                None
            }
        }
    }
}

type Header = [u8; 48];

fn number(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |all, &byte| all << 8 | u64::from(byte))
}

struct Session {
    stream: TcpStream,
    image: Arc<Image>,
    port: u16,
    status: u32,
    expected: u32,
    /// What arrived while the data of an order was being waited for.
    later: VecDeque<(Header, Vec<u8>)>,
}

/// What a command answers: its data, or why not.
type Answer = Result<Vec<u8>, [u8; 3]>;
const NOT_KNOWN: [u8; 3] = [5, 0x20, 0];

impl Session {
    fn new(stream: TcpStream, image: Arc<Image>, port: u16) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        image.sessions.fetch_add(1, Ordering::SeqCst);
        Ok(Self { stream, image, port, status: 1, expected: 1, later: VecDeque::new() })
    }

    fn receive(&mut self) -> io::Result<Option<(Header, Vec<u8>)>> {
        let mut header = [0; 48];
        if let Err(error) = self.stream.read_exact(&mut header) {
            let gone = [
                io::ErrorKind::UnexpectedEof,
                io::ErrorKind::ConnectionReset,
                io::ErrorKind::ConnectionAborted,
            ];
            return if gone.contains(&error.kind()) { Ok(None) } else { Err(error) };
        }
        let size = number(&header[5..8]) as usize;
        let mut data = vec![0; usize::from(header[4]) * 4 + size.next_multiple_of(4)];
        self.stream.read_exact(&mut data)?;
        data.drain(..usize::from(header[4]) * 4);
        data.truncate(size);
        Ok(Some((header, data)))
    }

    fn next(&mut self) -> io::Result<Option<(Header, Vec<u8>)>> {
        self.later.pop_front().map_or_else(|| self.receive(), |first| Ok(Some(first)))
    }

    /// Fills in the numbers of the session and sends it.
    fn send(&mut self, mut header: Header, data: &[u8], counts: bool) -> io::Result<()> {
        header[5..8].copy_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
        header[24..28].copy_from_slice(&self.status.to_be_bytes());
        header[28..32].copy_from_slice(&self.expected.to_be_bytes());
        header[32..36].copy_from_slice(&(self.expected + 32).to_be_bytes());
        self.status = self.status.wrapping_add(u32::from(counts));
        let mut all = header.to_vec();
        all.extend_from_slice(data);
        all.resize(all.len().next_multiple_of(4), 0);
        self.stream.write_all(&all)
    }

    fn serve(mut self) -> io::Result<()> {
        while let Some((header, data)) = self.next()? {
            let kind = header[0] & 0x3F;
            // What is not immediate moves the count of commands.
            if header[0] & 0x40 == 0 && kind != 5 {
                self.expected = number(&header[24..28]) as u32 + 1;
            }
            let mut answer: Header = [0; 48];
            answer[16..20].copy_from_slice(&header[16..20]);
            answer[1] = 0x80;
            match kind {
                0 => {
                    if header[16..20] != [0xFF; 4] {
                        answer[0] = 0x20;
                        answer[20..24].fill(0xFF);
                        self.send(answer, &data, true)?;
                    }
                }
                1 => self.command(&header, data)?,
                2 => {
                    // Whatever they want to give up on, it is given up.
                    answer[0] = 0x22;
                    self.send(answer, &[], true)?;
                }
                3 => self.login(&header, &data)?,
                4 => {
                    answer[0] = 0x24;
                    answer[20..24].fill(0xFF);
                    let port = self.port;
                    let text =
                        format!("TargetName={NAME}-{port}\0TargetAddress=127.0.0.1:{port},1\0");
                    self.send(answer, text.as_bytes(), true)?;
                }
                6 => {
                    answer[0] = 0x26;
                    return self.send(answer, &[], true);
                }
                _ => return Err(io::Error::other(format!("message {kind:#x}"))),
            }
        }
        Ok(())
    }

    fn login(&mut self, header: &Header, data: &[u8]) -> io::Result<()> {
        self.expected = number(&header[24..28]) as u32;
        let mut answer: Header = [0; 48];
        answer[0] = 0x23;
        answer[1] = header[1] & 0x8F;
        answer[8..14].copy_from_slice(&header[8..14]);
        answer[14..16].copy_from_slice(&1_u16.to_be_bytes());
        answer[16..20].copy_from_slice(&header[16..20]);
        let mut text = String::new();
        for pair in String::from_utf8_lossy(data).split_terminator('\0') {
            let Some((key, value)) = pair.split_once('=') else { continue };
            let value = match key {
                "AuthMethod" | "HeaderDigest" | "DataDigest" => "None",
                "MaxRecvDataSegmentLength" => "65536",
                "InitialR2T" | "ImmediateData" | "DataPDUInOrder" | "DataSequenceInOrder" => "Yes",
                "MaxConnections" | "MaxOutstandingR2T" => "1",
                "ErrorRecoveryLevel" | "DefaultTime2Retain" => "0",
                "DefaultTime2Wait" | "MaxBurstLength" | "FirstBurstLength" => value,
                "InitiatorName" | "TargetName" | "SessionType" | "InitiatorAlias" => continue,
                _ => "NotUnderstood",
            };
            text += &format!("{key}={value}\0");
        }
        if header[1] & 0x0C == 0 {
            text += "TargetPortalGroupTag=1\0";
        }
        self.send(answer, text.as_bytes(), true)
    }

    fn command(&mut self, header: &Header, mut data: Vec<u8>) -> io::Result<()> {
        let wanted = number(&header[20..24]) as usize;
        let order = &header[32..48];
        let (start, count) = match order[0] {
            0x28 | 0x2A => (number(&order[2..6]), number(&order[7..9])),
            0x88 | 0x8A => (number(&order[2..10]), number(&order[10..14])),
            0x08 | 0x0A => (number(&order[1..4]) & 0x1F_FFFF, number(&order[4..5])),
            _ => (0, 0),
        };
        let sectors = start..start + count;
        if header[1] & 0x20 != 0 && data.len() < wanted {
            // It is asked for in one go.
            let mut ask: Header = [0; 48];
            ask[0] = 0x31;
            ask[1] = 0x80;
            ask[16..20].copy_from_slice(&header[16..20]);
            ask[20..24].copy_from_slice(&header[16..20]);
            ask[40..44].copy_from_slice(&(data.len() as u32).to_be_bytes());
            ask[44..48].copy_from_slice(&((wanted - data.len()) as u32).to_be_bytes());
            self.send(ask, &[], false)?;
            while data.len() < wanted {
                match self.receive()? {
                    None => return Ok(()),
                    Some((part, more)) if part[0] & 0x3F == 5 && part[16..20] == header[16..20] => {
                        data.extend_from_slice(&more);
                    }
                    Some(other) => self.later.push_back(other),
                }
            }
        }
        let image = Arc::clone(&self.image);
        let answer = {
            let _arm = image.arm.lock().unwrap();
            self.obey(order, sectors, &data)
        };
        let mut done: Header = [0; 48];
        done[0] = 0x21;
        done[1] = 0x80;
        done[16..20].copy_from_slice(&header[16..20]);
        match answer {
            Ok(mut found) => {
                found.truncate(wanted);
                for (n, piece) in found.chunks(PIECE).enumerate() {
                    let mut part: Header = [0; 48];
                    part[0] = 0x25;
                    part[1] = if (n + 1) * PIECE >= found.len() { 0x80 } else { 0 };
                    part[16..20].copy_from_slice(&header[16..20]);
                    part[20..24].fill(0xFF);
                    part[36..40].copy_from_slice(&(n as u32).to_be_bytes());
                    part[40..44].copy_from_slice(&((n * PIECE) as u32).to_be_bytes());
                    self.send(part, piece, false)?;
                }
                done[36..40].copy_from_slice(&(found.len().div_ceil(PIECE) as u32).to_be_bytes());
                if header[1] & 0x40 != 0 && found.len() < wanted {
                    done[1] |= 2;
                    done[44..48].copy_from_slice(&((wanted - found.len()) as u32).to_be_bytes());
                }
                self.send(done, &[], true)
            }
            Err([key, code, more]) => {
                done[3] = 2;
                let mut sense = vec![0, 18, 0x70, 0, key, 0, 0, 0, 0, 10, 0, 0, 0, 0, code, more];
                sense.resize(20, 0);
                self.send(done, &sense, true)
            }
        }
    }

    fn obey(&self, order: &[u8], sectors: Range<u64>, data: &[u8]) -> Answer {
        let total = self.image.data.lock().unwrap().len() / SECTOR;
        let place = sectors.start as usize * SECTOR..sectors.end as usize * SECTOR;
        if place.end > total * SECTOR {
            return Err([5, 0x21, 0]);
        }
        match order[0] {
            0x08 | 0x28 | 0x88 => match self.image.work(&sectors, false) {
                // The medium has an error that cannot be recovered.
                Some(_) => Err([3, 0x11, 0]),
                None => Ok(self.image.data.lock().unwrap()[place].to_vec()),
            },
            0x0A | 0x2A | 0x8A => {
                if self.image.work(&sectors, true).is_some() {
                    return Err([3, 0x0C, 0]);
                }
                self.image.data.lock().unwrap()[place].copy_from_slice(data);
                Ok(Vec::new())
            }
            // Ready, start and stop, let it be taken out, send to the medium, verify.
            0x00 | 0x1B | 0x1E | 0x35 | 0x91 | 0x2F | 0x8F => Ok(Vec::new()),
            0x12 => Ok(self.introduce(order)),
            0x25 => {
                let last = (total as u32 - 1).to_be_bytes();
                Ok([last, (SECTOR as u32).to_be_bytes()].concat())
            }
            0x9E if order[1] & 0x1F == 0x10 => {
                let mut all = (total as u64 - 1).to_be_bytes().to_vec();
                all.extend_from_slice(&(SECTOR as u32).to_be_bytes());
                all.resize(32, 0);
                Ok(all)
            }
            0x1A => Ok(vec![3, 0, 0, 0]),
            0x5A => Ok(vec![0, 6, 0, 0, 0, 0, 0, 0]),
            0xA0 => Ok([vec![0, 0, 0, 8], vec![0; 12]].concat()),
            _ => Err(NOT_KNOWN),
        }
    }

    fn introduce(&self, order: &[u8]) -> Vec<u8> {
        let serial = format!("FIU{}", self.port);
        let page =
            |code: u8, content: &[u8]| [&[0, code, 0, content.len() as u8][..], content].concat();
        if order[1] & 1 == 0 {
            let mut all = vec![0, 0, 6, 0x12, 31, 0, 0, 2];
            all.extend_from_slice(b"FiuLab  Failing disk    1   ");
            return all;
        }
        match order[2] {
            0x00 => page(0, &[0x00, 0x80, 0x83, 0xB1]),
            0x80 => page(0x80, serial.as_bytes()),
            0x83 => {
                let id = format!("FiuLab  {serial}");
                page(0x83, &[&[2, 1, 0, id.len() as u8][..], id.as_bytes()].concat())
            }
            // It turns, at 5400 revolutions per minute.
            0xB1 => page(0xB1, &[&5400_u16.to_be_bytes()[..], &[0; 58]].concat()),
            other => page(other, &[]),
        }
    }
}

/// How long something takes.
pub fn timed<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let begun = Instant::now();
    (work(), begun.elapsed())
}
