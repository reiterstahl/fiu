//! Content checks shared by publication, recovery and the last step of a move.

use super::file::digest;
use super::patience::ask;
use super::{Request, Side};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_NO_BUFFERING, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
};

/// The two handles are held throughout. Cancellation must never compare equal to cancellation.
/// `read` hears of every block, of one side and then of the other.
pub(super) fn same(
    request: &Request,
    from: &Arc<File>,
    to: &Arc<File>,
    size: u64,
    read: &dyn Fn(u64),
) -> io::Result<bool> {
    let Some(expected) = digest(request, Side::Source, from, size, read)? else {
        return Ok(false);
    };
    Ok(digest(request, Side::Destination, to, size, read)? == Some(expected))
}

pub(super) fn both(from: &Path, to: &Path, stream: &OsStr) -> [OsString; 2] {
    [from, to].map(|path| {
        let mut path = path.as_os_str().to_owned();
        path.push(stream);
        path
    })
}

/// Every named stream on the source must be present, with its full content. The caller handles
/// drives which do not support named streams. Never turn a read error into a successful comparison.
pub(super) fn streams(
    request: &Request,
    source: &Path,
    destination: &Path,
    streams: &[(OsString, u64)],
) -> io::Result<bool> {
    for (name, size) in streams {
        let [from, to] = both(source, destination, name);
        let open = |side, path: OsString, flags| {
            ask(request, side, move || {
                let file = File::options()
                    .read(true)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | flags)
                    .open(path)?;
                Ok((file.metadata()?.len(), Arc::new(file)))
            })
        };
        let (length, from) = open(Side::Source, from, 0)?;
        let (there, to) = match open(Side::Destination, to, FILE_FLAG_NO_BUFFERING) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            result => result?,
        };
        if length != *size || there != *size || !same(request, &from, &to, *size, &|_| ())? {
            return Ok(false);
        }
    }
    Ok(true)
}
