//! The few file operations the standard library does not offer. Every call to Windows is here.

use std::any::Any;
use std::ffi::{OsString, c_void};
use std::fs::{File, Metadata};
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, BorrowedHandle};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::ptr;
use windows_sys::Wdk::Storage::FileSystem::{FileEaInformation, NtQueryInformationFile};
use windows_sys::Win32::Foundation::{
    ERROR_BAD_NET_NAME, ERROR_CRC, ERROR_DEV_NOT_EXIST, ERROR_DEVICE_HARDWARE_ERROR,
    ERROR_DEVICE_NOT_CONNECTED, ERROR_DISK_CORRUPT, ERROR_FILE_CORRUPT, ERROR_HANDLE_EOF,
    ERROR_INVALID_FUNCTION, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER, ERROR_IO_DEVICE,
    ERROR_MORE_DATA, ERROR_NETNAME_DELETED, ERROR_NO_SUCH_DEVICE, ERROR_NOT_READY,
    ERROR_NOT_SUPPORTED, ERROR_READ_FAULT, ERROR_SECTOR_NOT_FOUND, ERROR_SEM_TIMEOUT,
    ERROR_SHARING_VIOLATION, ERROR_UNEXP_NET_ERR,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, COPY_FILE_FAIL_IF_EXISTS, COPYFILE2_CALLBACK_CHUNK_FINISHED,
    COPYFILE2_CALLBACK_ERROR, COPYFILE2_CALLBACK_STREAM_STARTED, COPYFILE2_EXTENDED_PARAMETERS,
    COPYFILE2_MESSAGE, COPYFILE2_MESSAGE_ACTION, COPYFILE2_PROGRESS_CANCEL,
    COPYFILE2_PROGRESS_CONTINUE, COPYFILE2_PROGRESS_PAUSE, CopyFile2, FILE_ADD_FILE,
    FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_ENCRYPTED,
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SPARSE_FILE, FILE_ATTRIBUTE_SYSTEM, FILE_BASIC_INFO,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FileBasicInfo,
    FileDispositionInfo, FileDispositionInfoEx, FileIdInfo, FileRenameInfo, FileStreamInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
    SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

/// Only the headers for drivers have it.
const FILE_NAMED_STREAMS: u32 = 0x4_0000;

pub(crate) fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Whether somebody else is using the file in a way that does not let us in.
pub fn is_busy(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32)
}

/// Whether the disk is there but could not read that part of it.
pub fn is_unreadable(error: &io::Error) -> bool {
    let code = error.raw_os_error().map(|code| code as u32);
    matches!(code, Some(ERROR_CRC | ERROR_SECTOR_NOT_FOUND | ERROR_READ_FAULT))
}

/// The same, or anything else that a worn out disk says.
pub fn is_damaged(error: &io::Error) -> bool {
    is_unreadable(error)
        || matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(
                ERROR_SEM_TIMEOUT
                    | ERROR_DEVICE_HARDWARE_ERROR
                    | ERROR_IO_DEVICE
                    | ERROR_FILE_CORRUPT
                    | ERROR_DISK_CORRUPT
            )
        )
}

/// Whether it sounds like the drive, or the server, has just gone away.
pub fn is_cut(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(
            ERROR_INVALID_HANDLE
                | ERROR_NOT_READY
                | ERROR_DEV_NOT_EXIST
                | ERROR_UNEXP_NET_ERR
                | ERROR_NETNAME_DELETED
                | ERROR_BAD_NET_NAME
                | ERROR_NO_SUCH_DEVICE
                | ERROR_IO_DEVICE
                | ERROR_DEVICE_NOT_CONNECTED
        )
    )
}

/// What `CopyFile2` tells while it works.
pub enum CopyEvent<'a> {
    /// Both files are open and nothing has been written yet.
    Opened { source: BorrowedHandle<'a>, destination: BorrowedHandle<'a> },
    /// Bytes copied so far, counting every stream.
    Bytes(u64),
    /// Something went wrong, and the copy is about to end with that error.
    Failed,
}

/// What to do after a [`CopyEvent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    GoOn,
    /// Ends with an error, and Windows deletes what it had written.
    Cancel,
    /// Ends with an error, and what was written stays. Windows calls it a pause; what it calls
    /// stopping deletes the file.
    Stop,
}

struct Watcher<'a> {
    watch: &'a mut dyn FnMut(CopyEvent) -> Next,
    opened: bool,
    panic: Option<Box<dyn Any + Send>>,
}

/// `CopyFile2` to a name that must not exist. `watch` decides at each event whether to go on.
pub fn copy_new(
    from: &Path,
    to: &Path,
    watch: &mut dyn FnMut(CopyEvent) -> Next,
) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    let mut watcher = Watcher { watch, opened: false, panic: None };
    let parameters = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS,
        pfCancel: ptr::null_mut(),
        pProgressRoutine: Some(on_message),
        pvCallbackContext: ptr::from_mut(&mut watcher).cast(),
    };
    // SAFETY: both paths are null-terminated and, like the parameters, outlive the call. The context
    // points to `watcher`, which nobody else touches until the call returns: `CopyFile2` is
    // synchronous and does not keep it.
    let result = unsafe { CopyFile2(from.as_ptr(), to.as_ptr(), &parameters) };
    if let Some(payload) = watcher.panic {
        panic::resume_unwind(payload);
    }
    if result < 0 {
        // An HRESULT made from a system error keeps the code in its lower half.
        return Err(io::Error::from_raw_os_error(result & 0xFFFF));
    }
    Ok(())
}

/// # Safety
/// Only for `CopyFile2`, with a context that points to a `Watcher` nobody else is using.
unsafe extern "system" fn on_message(
    message: *const COPYFILE2_MESSAGE,
    context: *const c_void,
) -> COPYFILE2_MESSAGE_ACTION {
    // SAFETY: `copy_new` passes a pointer to its own `Watcher`, made from a mutable reference, and
    // `CopyFile2` sends one message at a time.
    let watcher = unsafe { &mut *context.cast_mut().cast::<Watcher>() };
    // SAFETY: the message is valid until this function returns.
    let message = unsafe { &*message };
    // A panic must not cross into Windows. `copy_new` lets it go on.
    let go_on = panic::catch_unwind(AssertUnwindSafe(|| match message.Type {
        COPYFILE2_CALLBACK_STREAM_STARTED if !watcher.opened => {
            watcher.opened = true;
            // SAFETY: the type says which member of the union is in use, and both handles stay open
            // until this function returns.
            let (source, destination) = unsafe {
                let info = message.Info.StreamStarted;
                (
                    BorrowedHandle::borrow_raw(info.hSourceFile),
                    BorrowedHandle::borrow_raw(info.hDestinationFile),
                )
            };
            (watcher.watch)(CopyEvent::Opened { source, destination })
        }
        COPYFILE2_CALLBACK_CHUNK_FINISHED => {
            // SAFETY: the type says which member of the union is in use.
            let bytes = unsafe { message.Info.ChunkFinished.uliTotalBytesTransferred };
            (watcher.watch)(CopyEvent::Bytes(bytes))
        }
        // It failed. If we do not object, it deletes what it had written.
        COPYFILE2_CALLBACK_ERROR => (watcher.watch)(CopyEvent::Failed),
        _ => Next::GoOn,
    }));
    match go_on {
        Ok(Next::GoOn) => COPYFILE2_PROGRESS_CONTINUE,
        Ok(Next::Cancel) => COPYFILE2_PROGRESS_CANCEL,
        Ok(Next::Stop) => COPYFILE2_PROGRESS_PAUSE,
        Err(payload) => {
            watcher.panic = Some(payload);
            COPYFILE2_PROGRESS_CANCEL
        }
    }
}

/// Renames an open file, failing if the name is taken. The handle needs `DELETE` access.
pub fn rename_new(file: &File, to: &Path) -> io::Result<()> {
    rename(file, to, false)
}

/// Renames an open file and, in the same step, deletes the one that had that name.
pub fn rename_over(file: &File, to: &Path) -> io::Result<()> {
    rename(file, to, true)
}

fn rename(file: &File, to: &Path, replace: bool) -> io::Result<()> {
    let name = wide(to);
    let name_bytes = size_of_val(name.as_slice());
    let size = offset_of!(FILE_RENAME_INFO, FileName) + name_bytes;
    // Eight-byte pieces, so the structure is aligned.
    let mut buffer = vec![0_u64; size.max(size_of::<FILE_RENAME_INFO>()).div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: `buffer` is aligned, zeroed and large enough for the structure followed by the whole
    // name with its terminator. Zero already means "no root directory". It
    // outlives the call, and `file` keeps the handle open.
    check(unsafe {
        (*info).Anonymous.ReplaceIfExists = replace.into();
        (*info).FileNameLength = (name_bytes - 2) as u32;
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            ptr::addr_of_mut!((*info).FileName).cast(),
            name.len(),
        );
        SetFileInformationByHandle(file.as_raw_handle(), FileRenameInfo, info.cast(), size as u32)
    })
}

/// Whether a file is only its content, dates and simple attributes. If it has something else, such as
/// another stream inside, `CopyFile2` knows how to copy it.
pub fn is_plain(file: &File, metadata: &Metadata) -> bool {
    let special = FILE_ATTRIBUTE_ENCRYPTED | FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED;
    metadata.file_attributes() & special == 0 && !has_streams(file) && !has_extended(file)
}

/// Whether all it has, besides its content, are dates, simple attributes and other streams.
pub fn is_almost_plain(file: &File, metadata: &Metadata) -> bool {
    let special = FILE_ATTRIBUTE_ENCRYPTED | FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED;
    metadata.file_attributes() & special == 0 && !has_extended(file)
}

/// The other streams of a file, by the name that goes after its own, and their size.
pub fn streams(file: &File) -> io::Result<Vec<(OsString, u64)>> {
    let mut buffer = vec![0_u64; 128];
    loop {
        // SAFETY: the pointer and the size describe `buffer`, which is aligned and outlives the
        // call.
        let result = check(unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStreamInfo,
                buffer.as_mut_ptr().cast(),
                size_of_val(buffer.as_slice()) as u32,
            )
        });
        match result.map_err(|e| (e.raw_os_error().map(|code| code as u32), e)) {
            Ok(()) => break,
            Err((Some(ERROR_MORE_DATA), e)) if buffer.len() > 1 << 16 => return Err(e),
            Err((Some(ERROR_MORE_DATA), _)) => buffer = vec![0; buffer.len() * 2],
            // It has no streams, or its file system does not know what they are.
            Err((Some(ERROR_HANDLE_EOF | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED), _)) => {
                return Ok(Vec::new());
            }
            Err((_, e)) => return Err(e),
        }
    }
    let bytes: Vec<u8> = buffer.iter().flat_map(|piece| piece.to_le_bytes()).collect();
    let number = |place: usize| bytes[place..].first_chunk().copied().map_or(0, u32::from_le_bytes);
    let mut found = Vec::new();
    let mut place = 0;
    // Each one: where the next one is, the length of its name in bytes, its size, the room that it
    // takes, and its name.
    while let Some(name) = bytes.get(place + 24..place + 24 + number(place + 4) as usize) {
        let units: Vec<_> =
            name.as_chunks().0.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
        let size = u64::from(number(place + 8)) | u64::from(number(place + 12)) << 32;
        let name = OsString::from_wide(&units);
        if name != "::$DATA" {
            found.push((name, size));
        }
        match number(place) as usize {
            0 => break,
            next => place += next,
        }
    }
    Ok(found)
}

/// Whether the drive where a file is can keep more than one stream in each.
pub fn keeps_streams(file: &File) -> bool {
    let mut flags = 0;
    // SAFETY: `flags` outlives the call, and a null pointer means that nobody wants the rest.
    let result = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut flags,
            ptr::null_mut(),
            0,
        )
    };
    result != 0 && flags & FILE_NAMED_STREAMS != 0
}

/// Whether a file has other streams that would be lost with it. The mark that browsers leave on what
/// they download does not count.
pub fn has_more(file: &File) -> io::Result<bool> {
    Ok(are_more(&streams(file)?))
}

/// The same, once its streams are known.
pub fn are_more(streams: &[(OsString, u64)]) -> bool {
    let is_mark = |name: &OsString| name.eq_ignore_ascii_case(":Zone.Identifier:$DATA");
    streams.iter().any(|(name, _)| !is_mark(name))
}

/// Whether it has more than its main stream.
fn has_streams(file: &File) -> bool {
    // Room for the main one and a little more. If there are others and they do not fit, it fails.
    let mut buffer = [0_u64; 16];
    // SAFETY: the pointer and the size describe `buffer`, which is aligned and outlives the call.
    let result = check(unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
        )
    });
    match result {
        // The first field says where the next one is, if there is one.
        Ok(()) => buffer[0] as u32 != 0,
        // File systems without streams say that they do not know what this is.
        Err(e) => !matches!(
            e.raw_os_error().map(|code| code as u32),
            Some(ERROR_HANDLE_EOF | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED)
        ),
    }
}

/// Whether it has extended attributes, such as the ones that Linux on Windows adds.
fn has_extended(file: &File) -> bool {
    let mut status = IO_STATUS_BLOCK::default();
    let mut size = 0_u32;
    // SAFETY: the pointer and the size describe `size`, which is all that this kind of information
    // is, and both outlive the call.
    let result = unsafe {
        NtQueryInformationFile(
            file.as_raw_handle(),
            &mut status,
            ptr::from_mut(&mut size).cast(),
            size_of_val(&size) as u32,
            FileEaInformation,
        )
    };
    result >= 0 && size != 0
}

/// Deletes an open file even if it is read-only. The handle needs `DELETE` access.
pub fn delete_read_only(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    // SAFETY: the pointer and the size describe `info`, which outlives the call.
    check(unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            ptr::from_ref(&info).cast(),
            size_of_val(&info) as u32,
        )
    })
}

/// The same in two steps, for file systems that reject the direct way. The handle also needs
/// `FILE_WRITE_ATTRIBUTES`.
#[expect(clippy::permissions_set_readonly_false, reason = "the warning is about Unix")]
pub fn delete_after_clearing(file: &File) -> io::Result<()> {
    let mut permissions = file.metadata()?.permissions();
    permissions.set_readonly(false);
    file.set_permissions(permissions)?;
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // SAFETY: the pointer and the size describe `info`, which outlives the call.
    check(unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&info).cast(),
            size_of_val(&info) as u32,
        )
    })
}

/// Deletes an open file whatever its attributes and file system. The handle needs `DELETE` and
/// `FILE_WRITE_ATTRIBUTES` access, and the file is gone once every handle is closed.
pub fn delete(file: &File) -> io::Result<()> {
    match delete_read_only(file) {
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => {
            delete_after_clearing(file)
        }
        result => result,
    }
}

/// Tells two files apart, whatever their paths say.
///
/// On exFAT it changes when the file is renamed, so there it is only good while the name stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    /// NTFS and ReFS.
    Long { volume: u64, file: [u8; 16] },
    /// The older kind, the only one exFAT has.
    Short { volume: u32, file: u64 },
}

pub fn identity(file: &impl AsRawHandle) -> io::Result<Identity> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the pointer and the size describe `info`, which outlives the call.
    let long = check(unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            ptr::from_mut(&mut info).cast(),
            size_of_val(&info) as u32,
        )
    });
    match long {
        Ok(()) => {
            Ok(Identity::Long { volume: info.VolumeSerialNumber, file: info.FileId.Identifier })
        }
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) => {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            // SAFETY: `info` outlives the call.
            check(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) })?;
            Ok(Identity::Short {
                volume: info.dwVolumeSerialNumber,
                file: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
            })
        }
        Err(e) => Err(e),
    }
}

/// Changes dates and attributes together. The handle needs `FILE_WRITE_ATTRIBUTES` access.
/// Whatever is `None` stays as it is.
pub fn dress(
    file: &impl AsRawHandle,
    created: Option<u64>,
    written: Option<u64>,
    attributes: Option<u32>,
) -> io::Result<()> {
    let info = FILE_BASIC_INFO {
        CreationTime: created.unwrap_or(0).cast_signed(),
        LastAccessTime: 0,
        LastWriteTime: written.unwrap_or(0).cast_signed(),
        ChangeTime: 0,
        // Zero means "leave it", so having no attributes has its own value.
        FileAttributes: attributes
            .map_or(0, |some| if some == 0 { FILE_ATTRIBUTE_NORMAL } else { some }),
    };
    // SAFETY: the pointer and the size describe `info`, which outlives the call.
    check(unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileBasicInfo,
            ptr::from_ref(&info).cast(),
            size_of_val(&info) as u32,
        )
    })
}

/// Whether it was created and written when the other one was, as far as its drive can tell: some only
/// write down even seconds.
pub fn has_dates_of(one: &Metadata, other: &Metadata) -> bool {
    const TWO_SECONDS: u64 = 20_000_000;
    let are_close = |a: u64, b: u64| a.abs_diff(b) <= TWO_SECONDS;
    are_close(one.creation_time(), other.creation_time())
        && are_close(one.last_write_time(), other.last_write_time())
}

/// The attributes that make sense on any drive. Being compressed or encrypted is not one of them.
pub fn plain_attributes(of: &Metadata) -> u32 {
    of.file_attributes()
        & (FILE_ATTRIBUTE_READONLY
            | FILE_ATTRIBUTE_HIDDEN
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_ARCHIVE
            | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED)
}

/// Sends the names inside a folder to the drive. The network has no way to ask for that: there, the
/// server decides when to do it, although the content of each file was sent on its own.
pub fn flush_folder(folder: &File) -> io::Result<()> {
    match folder.sync_all() {
        Err(e) if e.raw_os_error() == Some(ERROR_INVALID_FUNCTION as i32) => Ok(()),
        result => result,
    }
}

/// Opens a folder, or whatever has that name, so that nobody can rename or delete it. It can be
/// listed, dressed and flushed, which sends the names inside it to the drive.
pub fn open_folder(path: &Path) -> io::Result<File> {
    File::options()
        .access_mode(
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | FILE_ADD_FILE | FILE_WRITE_ATTRIBUTES,
        )
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}
