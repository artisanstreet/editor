use super::MountError;
use crate::Folder;
use std::{path::Path, ptr};
use windows::{
    Win32::Storage::{
        CloudFilters as cf,
        FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_BASIC_INFO,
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
            Primary: cf::CF_POPULATION_POLICY_ALWAYS_FULL,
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

pub(super) fn populate(
    path: &Path,
    folders: &[Folder],
    mut record: impl FnMut(&Folder) -> Result<(), MountError>,
) -> Result<(), MountError> {
    if folders.is_empty() {
        return Ok(());
    }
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
                Flags: cf::CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC
                    | cf::CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION,
                ..Default::default()
            }
        })
        .collect::<Vec<_>>();
    let failure = |source| MountError::Populate {
        path: path.to_owned(),
        source,
    };
    let mut processed = 0;
    let result = unsafe {
        cf::CfCreatePlaceholders(
            &HSTRING::from(path.as_os_str()),
            &mut entries,
            cf::CF_CREATE_FLAG_STOP_ON_ERROR,
            Some(&raw mut processed),
        )
    };
    for (entry, folder) in entries.iter().zip(folders).take(processed as usize) {
        entry.Result.ok().map_err(failure)?;
        record(folder)?;
    }
    result.map_err(failure)
}
