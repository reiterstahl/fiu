//! The few file operations the facts need and the standard library does not offer.

use std::fs::File;
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, COPY_FILE_FAIL_IF_EXISTS, COPYFILE2_EXTENDED_PARAMETERS, CopyFile2,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_ID_INFO, FILE_RENAME_INFO,
    FileDispositionInfo, FileDispositionInfoEx, FileIdInfo, FileRenameInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx, SetFileInformationByHandle,
};

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// `CopyFile2` to a name that must not exist.
pub fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    let parameters = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS,
        pfCancel: ptr::null_mut(),
        pProgressRoutine: None,
        pvCallbackContext: ptr::null_mut(),
    };
    // SAFETY: both paths are null-terminated and, like the parameters, outlive the call. There is no
    // callback and no cancel flag.
    let result = unsafe { CopyFile2(from.as_ptr(), to.as_ptr(), &parameters) };
    if result < 0 {
        // An HRESULT made from a system error keeps the code in its lower half.
        return Err(io::Error::from_raw_os_error(result & 0xFFFF));
    }
    Ok(())
}

/// Renames an open file, failing if the name is taken. The handle needs `DELETE` access.
pub fn rename_new(file: &File, to: &Path) -> io::Result<()> {
    let name = wide(to);
    let name_bytes = size_of_val(name.as_slice());
    let size = offset_of!(FILE_RENAME_INFO, FileName) + name_bytes;
    // Eight-byte pieces, so the structure is aligned.
    let mut buffer = vec![0_u64; size.max(size_of::<FILE_RENAME_INFO>()).div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: `buffer` is aligned, zeroed and large enough for the structure followed by the whole
    // name with its terminator. Zero already means "do not replace" and "no root directory". It
    // outlives the call, and `file` keeps the handle open.
    check(unsafe {
        (*info).FileNameLength = (name_bytes - 2) as u32;
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            ptr::addr_of_mut!((*info).FileName).cast(),
            name.len(),
        );
        SetFileInformationByHandle(file.as_raw_handle(), FileRenameInfo, info.cast(), size as u32)
    })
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

/// The older identity: a 32-bit serial number and a 64-bit identifier. The only one exFAT has.
pub fn short_identity(file: &File) -> io::Result<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `info` outlives the call.
    check(unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) })?;
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    Ok((info.dwVolumeSerialNumber, index))
}

/// The volume's serial number and the file's identifier inside it.
pub fn identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the pointer and the size describe `info`, which outlives the call.
    check(unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            ptr::from_mut(&mut info).cast(),
            size_of_val(&info) as u32,
        )
    })?;
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}
