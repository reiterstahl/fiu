//! A folder like the ones of OneDrive: its files are in "the cloud", which is this same process, and
//! Windows asks for their content when somebody reads them.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{STATUS_SUCCESS, STATUS_UNSUCCESSFUL};
use windows_sys::Win32::Storage::CloudFilters::*;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO,
};
use windows_sys::core::{GUID, HRESULT, w};

/// What is downloaded at once.
const PIECE: usize = 1 << 20;

/// 01/01/2020, as Windows counts time.
const DATE: i64 = 132_223_104_000_000_000;

/// Windows gets lost if two folders come or go at once.
static TURN: Mutex<()> = Mutex::new(());

#[derive(Default)]
struct Provider {
    contents: Mutex<Vec<Vec<u8>>>,
    is_offline: AtomicBool,
    served: AtomicU64,
    /// Milliseconds before each piece.
    pause: AtomicU64,
}

pub struct Cloud {
    root: PathBuf,
    key: CF_CONNECTION_KEY,
    provider: Box<Provider>,
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn check(result: HRESULT) -> io::Result<()> {
    if result < 0 { Err(io::Error::from_raw_os_error(result)) } else { Ok(()) }
}

/// Somebody is reading a file that is not here.
unsafe extern "system" fn fetch(
    info: *const CF_CALLBACK_INFO,
    parameters: *const CF_CALLBACK_PARAMETERS,
) {
    // SAFETY: Windows calls this with both valid, for the kind of request that was registered. The
    // context is the provider, which lives until it is disconnected.
    let (info, wanted, provider) = unsafe {
        let info = &*info;
        (info, &(*parameters).Anonymous.FetchData, &*info.CallbackContext.cast::<Provider>())
    };
    // SAFETY: every file was created with its number as its identity.
    let number = unsafe { info.FileIdentity.cast::<u32>().read_unaligned() };
    let contents = provider.contents.lock().unwrap();
    let from = wanted.RequiredFileOffset as usize;
    let wanted = &contents[number as usize][from..from + wanted.RequiredLength as usize];
    let is_offline = provider.is_offline.load(Ordering::Relaxed);
    let pause = Duration::from_millis(provider.pause.load(Ordering::Relaxed));
    let operation = CF_OPERATION_INFO {
        StructSize: size_of::<CF_OPERATION_INFO>() as u32,
        Type: CF_OPERATION_TYPE_TRANSFER_DATA,
        ConnectionKey: info.ConnectionKey,
        TransferKey: info.TransferKey,
        CorrelationVector: ptr::null(),
        SyncStatus: ptr::null(),
        RequestKey: info.RequestKey,
    };
    for (number, piece) in wanted.chunks(PIECE).enumerate() {
        thread::sleep(pause);
        let mut answer = CF_OPERATION_PARAMETERS {
            ParamSize: size_of::<CF_OPERATION_PARAMETERS>() as u32,
            Anonymous: CF_OPERATION_PARAMETERS_0 {
                TransferData: CF_OPERATION_PARAMETERS_0_0 {
                    Flags: 0,
                    CompletionStatus: if is_offline { STATUS_UNSUCCESSFUL } else { STATUS_SUCCESS },
                    Buffer: if is_offline { ptr::null() } else { piece.as_ptr().cast() },
                    Offset: (from + number * PIECE) as i64,
                    Length: if is_offline { wanted.len() } else { piece.len() } as i64,
                },
            },
        };
        // SAFETY: both structures and what they point to outlive the call.
        let result = unsafe { CfExecute(&operation, &mut answer) };
        if result < 0 || is_offline {
            return;
        }
        provider.served.fetch_add(piece.len() as u64, Ordering::Relaxed);
    }
}

impl Cloud {
    /// `root` has to exist, on an NTFS drive.
    pub fn new(root: &Path) -> io::Result<Self> {
        let provider = Box::<Provider>::default();
        let path = wide(root);
        let registration = CF_SYNC_REGISTRATION {
            StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
            ProviderName: w!("Fiu lab"),
            ProviderVersion: w!("1"),
            SyncRootIdentity: ptr::null(),
            SyncRootIdentityLength: 0,
            FileIdentity: ptr::null(),
            FileIdentityLength: 0,
            ProviderId: GUID::from_u128(0x5b1d_7c2e_0f5a_4a83_9d0e_64f0_0f1a_b001),
        };
        // SAFETY: zero is a valid value for every field.
        let mut policies: CF_SYNC_POLICIES = unsafe { std::mem::zeroed() };
        policies.StructSize = size_of::<CF_SYNC_POLICIES>() as u32;
        policies.Hydration.Primary = CF_HYDRATION_POLICY_FULL;
        policies.Population.Primary = CF_POPULATION_POLICY_ALWAYS_FULL;
        let table = [
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_FETCH_DATA, Callback: Some(fetch) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_NONE, Callback: None },
        ];
        // SAFETY: zero is a valid value, and it is filled by the call.
        let mut key: CF_CONNECTION_KEY = unsafe { std::mem::zeroed() };
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: everything outlives the calls, and the provider lives until `drop` disconnects it.
        unsafe {
            let flags = CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT;
            check(CfRegisterSyncRoot(path.as_ptr(), &registration, &policies, flags))?;
            let context = ptr::from_ref::<Provider>(&provider).cast::<c_void>();
            let connected = check(CfConnectSyncRoot(
                path.as_ptr(),
                table.as_ptr(),
                context,
                CF_CONNECT_FLAG_NONE,
                &mut key,
            ));
            if let Err(error) = connected {
                CfUnregisterSyncRoot(path.as_ptr());
                return Err(error);
            }
        }
        Ok(Self { root: root.to_owned(), key, provider })
    }

    /// A file that is only in the cloud. Its folder has to exist.
    pub fn file(&self, name: &str, content: Vec<u8>) -> io::Result<()> {
        let mut contents = self.provider.contents.lock().unwrap();
        contents.push(content);
        let number = contents.len() as u32 - 1;
        let size = contents[number as usize].len();
        drop(contents);
        self.create(name, number, size as i64, FILE_ATTRIBUTE_NORMAL)
    }

    pub fn folder(&self, name: &str) -> io::Result<()> {
        self.create(name, 0, 0, FILE_ATTRIBUTE_DIRECTORY)
    }

    fn create(&self, name: &str, number: u32, size: i64, attributes: u32) -> io::Result<()> {
        let path = self.root.join(name);
        let (folder, name) = (path.parent().unwrap(), path.file_name().unwrap());
        let (folder, name) = (wide(folder), wide(Path::new(name)));
        let mut wanted = CF_PLACEHOLDER_CREATE_INFO {
            RelativeFileName: name.as_ptr(),
            FsMetadata: CF_FS_METADATA {
                BasicInfo: FILE_BASIC_INFO {
                    CreationTime: DATE,
                    LastAccessTime: DATE,
                    LastWriteTime: DATE,
                    ChangeTime: DATE,
                    FileAttributes: attributes,
                },
                FileSize: size,
            },
            FileIdentity: ptr::from_ref(&number).cast(),
            FileIdentityLength: size_of::<u32>() as u32,
            Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC
                | CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION,
            Result: 0,
            CreateUsn: 0,
        };
        // SAFETY: the structure and what it points to outlive the call.
        check(unsafe {
            CfCreatePlaceholders(
                folder.as_ptr(),
                &mut wanted,
                1,
                CF_CREATE_FLAG_NONE,
                ptr::null_mut(),
            )
        })?;
        check(wanted.Result)
    }

    /// As when there is no internet: nothing can be downloaded.
    pub fn go_offline(&self, is_offline: bool) {
        self.provider.is_offline.store(is_offline, Ordering::Relaxed);
    }

    /// How long each megabyte takes to arrive.
    pub fn slow_down(&self, pause: Duration) {
        self.provider.pause.store(pause.as_millis() as u64, Ordering::Relaxed);
    }

    /// How many bytes were downloaded.
    pub fn served(&self) -> u64 {
        self.provider.served.load(Ordering::Relaxed)
    }
}

impl Drop for Cloud {
    fn drop(&mut self) {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the key is the one that connecting gave, and the path is null-terminated.
        unsafe {
            CfDisconnectSyncRoot(self.key);
            CfUnregisterSyncRoot(wide(&self.root).as_ptr());
        }
    }
}
