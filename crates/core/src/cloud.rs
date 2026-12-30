//! Files that are only in the cloud, as those of OneDrive. Windows shows them like any other, and
//! downloads them when somebody reads them.

use std::fs::{File, Metadata};
use std::io;
use std::os::windows::fs::{FileExt, MetadataExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
};
use windows_sys::Win32::System::IO::CancelSynchronousIo;

const BLOCK: usize = 1 << 20;
/// How long it takes to notice that somebody wants to stop.
const GLANCE: Duration = Duration::from_millis(100);

/// Whether reading it means downloading it.
pub fn is_away(metadata: &Metadata) -> bool {
    let away = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN;
    metadata.file_attributes() & away != 0
}

/// Reads a whole file so that Windows downloads it. `false` if it was stopped before the end.
///
/// Opening it, or a single read, may take as long as the whole download. So another thread does it, and this one can
/// interrupt it.
pub(crate) fn bring(path: &Path, may_go_on: &dyn Fn() -> bool) -> io::Result<bool> {
    let path = path.to_owned();
    // While it is paused nobody receives, and the next block is not asked for.
    let (sender, receiver) = sync_channel(0);
    let reader = thread::Builder::new().spawn(move || {
        let file = File::open(path)?;
        let mut block = vec![0; BLOCK];
        let mut place = 0;
        loop {
            let bytes = file.seek_read(&mut block, place)?;
            place += bytes as u64;
            if bytes == 0 || sender.send(()).is_err() {
                return Ok(());
            }
        }
    })?;
    let mut is_stopped = false;
    while let Ok(()) | Err(RecvTimeoutError::Timeout) = receiver.recv_timeout(GLANCE) {
        if !may_go_on() {
            is_stopped = true;
            break;
        }
    }
    drop(receiver);
    if !is_stopped {
        let result = reader.join().unwrap_or_else(|_| Err(io::Error::other("the reader died")));
        return result.map(|()| true);
    }
    // Asking Windows to give up may take as long as what it was doing, so nobody waits for that. At
    // worst that thread ends on its own when the download does.
    thread::spawn(move || {
        while !reader.is_finished() {
            // SAFETY: the handle belongs to a thread that has not been joined. If it is not waiting
            // for Windows at this moment, nothing happens, and so it is asked again.
            unsafe { CancelSynchronousIo(reader.as_raw_handle()) };
            thread::sleep(GLANCE);
        }
    });
    Ok(false)
}
