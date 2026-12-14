use super::Session;
use crate::{Failure, Folder, FolderId};
use crate::{SourceError, catalog::LookupError};
use std::{
    collections::HashMap,
    mem::offset_of,
    ptr,
    sync::{Arc, LazyLock, Mutex},
};
use windows::{
    Win32::{
        Foundation::{
            NTSTATUS, STATUS_CLOUD_FILE_ACCESS_DENIED, STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE,
            STATUS_CLOUD_FILE_NOT_IN_SYNC, STATUS_CLOUD_FILE_UNSUCCESSFUL, STATUS_SUCCESS,
        },
        Storage::{
            CloudFilters as cf,
            FileSystem::{
                FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_BASIC_INFO,
            },
        },
    },
    core::{GUID, HSTRING, PCWSTR, w},
};

pub(super) fn size<T>() -> u32 {
    u32::try_from(size_of::<T>()).expect("invariant: a Cloud Files structure fits a DWORD")
}

pub(super) fn register(path: &HSTRING) -> windows::core::Result<()> {
    let registration = cf::CF_SYNC_REGISTRATION {
        StructSize: size::<cf::CF_SYNC_REGISTRATION>(),
        ProviderName: w!("Artisan Editor"),
        ProviderVersion: w!("1"),
        ProviderId: GUID::from_u128(0xa89b205e_e5ac_4a47_aac5_482360bccca1),
        ..Default::default()
    };
    let policies = cf::CF_SYNC_POLICIES {
        StructSize: size::<cf::CF_SYNC_POLICIES>(),
        Hydration: cf::CF_HYDRATION_POLICY {
            Primary: cf::CF_HYDRATION_POLICY_ALWAYS_FULL,
            ..Default::default()
        },
        Population: cf::CF_POPULATION_POLICY {
            Primary: cf::CF_POPULATION_POLICY_FULL,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        cf::CfRegisterSyncRoot(
            path,
            &raw const registration,
            &raw const policies,
            cf::CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT
                | cf::CF_REGISTER_FLAG_MARK_IN_SYNC_ON_ROOT,
        )
    }
}

pub(super) fn unregister(path: &HSTRING) -> windows::core::Result<()> {
    unsafe { cf::CfUnregisterSyncRoot(path) }
}

static CONNECTIONS: LazyLock<Mutex<HashMap<i64, Arc<Session>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn connect(
    path: &HSTRING,
    session: Arc<Session>,
) -> windows::core::Result<cf::CF_CONNECTION_KEY> {
    let callbacks = [
        cf::CF_CALLBACK_REGISTRATION {
            Type: cf::CF_CALLBACK_TYPE_FETCH_PLACEHOLDERS,
            Callback: Some(fetch),
        },
        cf::CF_CALLBACK_REGISTRATION {
            Type: cf::CF_CALLBACK_TYPE_NONE,
            Callback: None,
        },
    ];
    let key =
        unsafe { cf::CfConnectSyncRoot(path, callbacks.as_ptr(), None, cf::CF_CONNECT_FLAG_NONE)? };
    let prior = CONNECTIONS
        .lock()
        .expect("invariant: projection connections are intact")
        .insert(key.0, session);
    assert!(
        prior.is_none(),
        "invariant: Cloud Files assigned duplicate connection key {}",
        key.0
    );
    Ok(key)
}

pub(super) fn disconnect(key: cf::CF_CONNECTION_KEY) -> windows::core::Result<()> {
    let result = unsafe { cf::CfDisconnectSyncRoot(key) };
    CONNECTIONS
        .lock()
        .expect("invariant: projection connections are intact")
        .remove(&key.0)
        .expect("invariant: disconnect refers to an active projection");
    result
}

fn placeholders<T>(
    folders: &[Folder],
    create: impl FnOnce(&mut [cf::CF_PLACEHOLDER_CREATE_INFO]) -> T,
) -> T {
    let names = folders
        .iter()
        .map(|folder| HSTRING::from(&folder.name))
        .collect::<Vec<_>>();
    let mut entries = folders
        .iter()
        .zip(&names)
        .map(|(folder, name)| {
            let time = folder
                .modified
                .saturating_add(11_644_473_600)
                .saturating_mul(10_000_000)
                .max(1);
            cf::CF_PLACEHOLDER_CREATE_INFO {
                RelativeFileName: PCWSTR(name.as_ptr()),
                FsMetadata: cf::CF_FS_METADATA {
                    BasicInfo: FILE_BASIC_INFO {
                        CreationTime: time,
                        LastAccessTime: time,
                        LastWriteTime: time,
                        ChangeTime: time,
                        FileAttributes: (FILE_ATTRIBUTE_DIRECTORY
                            | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED)
                            .0,
                    },
                    FileSize: 0,
                },
                FileIdentity: ptr::from_ref(&folder.id.0).cast(),
                FileIdentityLength: size::<u64>(),
                Flags: cf::CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
                ..Default::default()
            }
        })
        .collect::<Vec<_>>();
    create(&mut entries)
}

pub(super) fn populate(path: &HSTRING, folders: &[Folder]) -> windows::core::Result<()> {
    if folders.is_empty() {
        return Ok(());
    }
    placeholders(folders, |entries| {
        unsafe {
            cf::CfCreatePlaceholders(path, entries, cf::CF_CREATE_FLAG_STOP_ON_ERROR, None)?;
        }
        entries.iter().try_for_each(|entry| entry.Result.ok())
    })
}

fn status(error: &LookupError) -> NTSTATUS {
    match error {
        LookupError::Exchange {
            source: SourceError::Declined(Failure::Denied),
            ..
        } => STATUS_CLOUD_FILE_ACCESS_DENIED,
        LookupError::Missing(_)
        | LookupError::Outside { .. }
        | LookupError::Component(_)
        | LookupError::Exchange {
            source: SourceError::Declined(Failure::Gone | Failure::Expired),
            ..
        } => STATUS_CLOUD_FILE_NOT_IN_SYNC,
        LookupError::Exchange {
            source: SourceError::Network(_) | SourceError::Timeout(_) | SourceError::Cancelled,
            ..
        } => STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE,
        LookupError::Exchange {
            source: SourceError::Declined(Failure::Unavailable | Failure::TooLarge | Failure::Busy),
            ..
        }
        | LookupError::Names { .. }
        | LookupError::Invalid(_) => STATUS_CLOUD_FILE_UNSUCCESSFUL,
    }
}

unsafe extern "system" fn fetch(
    info: *const cf::CF_CALLBACK_INFO,
    _: *const cf::CF_CALLBACK_PARAMETERS,
) {
    let info = unsafe { &*info };
    let session = CONNECTIONS
        .lock()
        .expect("invariant: projection connections are intact")
        .get(&info.ConnectionKey.0)
        .cloned();
    let result = if let Some(session) = session
        && info.FileIdentityLength == size::<u64>()
        && !info.FileIdentity.is_null()
    {
        let folder = FolderId(unsafe { info.FileIdentity.cast::<u64>().read_unaligned() });
        match session.children(folder, info.FileId) {
            Ok(folders) => {
                placeholders(&folders, |entries| complete(info, STATUS_SUCCESS, entries))
            }
            Err(error) => {
                tracing::warn!(?folder, ?error, "Cannot load Explorer folders");
                complete(info, status(&error), &mut [])
            }
        }
    } else {
        complete(info, STATUS_CLOUD_FILE_NOT_IN_SYNC, &mut [])
    };
    if let Err(error) = result {
        tracing::warn!(file = info.FileId, %error, "Cannot complete Explorer directory request");
    }
}

fn complete(
    info: &cf::CF_CALLBACK_INFO,
    status: NTSTATUS,
    entries: &mut [cf::CF_PLACEHOLDER_CREATE_INFO],
) -> windows::core::Result<()> {
    let operation = cf::CF_OPERATION_INFO {
        StructSize: size::<cf::CF_OPERATION_INFO>(),
        Type: cf::CF_OPERATION_TYPE_TRANSFER_PLACEHOLDERS,
        ConnectionKey: info.ConnectionKey,
        TransferKey: info.TransferKey,
        CorrelationVector: info.CorrelationVector,
        RequestKey: info.RequestKey,
        ..Default::default()
    };
    let count = u32::try_from(entries.len())
        .expect("invariant: folder listings are bounded by the wire frame");
    let transfer = cf::CF_OPERATION_PARAMETERS_0_4 {
        Flags: if status == STATUS_SUCCESS {
            cf::CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_DISABLE_ON_DEMAND_POPULATION
                | cf::CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_STOP_ON_ERROR
        } else {
            cf::CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_NONE
        },
        CompletionStatus: status,
        PlaceholderTotalCount: i64::from(count),
        PlaceholderArray: if entries.is_empty() {
            ptr::null_mut()
        } else {
            entries.as_mut_ptr()
        },
        PlaceholderCount: count,
        EntriesProcessed: 0,
    };
    let mut parameters = cf::CF_OPERATION_PARAMETERS {
        ParamSize: u32::try_from(offset_of!(cf::CF_OPERATION_PARAMETERS, Anonymous))
            .expect("invariant: Cloud Files parameter offset fits a DWORD")
            + size::<cf::CF_OPERATION_PARAMETERS_0_4>(),
        Anonymous: cf::CF_OPERATION_PARAMETERS_0 {
            TransferPlaceholders: transfer,
        },
    };
    unsafe {
        cf::CfExecute(&raw const operation, &raw mut parameters)?;
    }
    entries.iter().try_for_each(|entry| entry.Result.ok())
}
