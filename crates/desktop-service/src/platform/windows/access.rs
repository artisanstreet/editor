use super::text::{read, wide};
use std::{
    os::windows::io::{AsRawHandle as _, BorrowedHandle},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HLOCAL, LocalFree},
        Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                ConvertStringSidToSidW, GetNamedSecurityInfoW, GetSecurityInfo, SDDL_REVISION_1,
                SE_FILE_OBJECT, SE_KERNEL_OBJECT,
            },
            DACL_SECURITY_INFORMATION, GetAce, INHERIT_ONLY_ACE, OBJECT_SECURITY_INFORMATION,
            OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
            PSID, SECURITY_ATTRIBUTES, SetFileSecurityW,
        },
        System::SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
    },
    core::{Error as OsError, PCWSTR, PWSTR},
};

pub(super) const SYSTEM: &str = "S-1-5-18";
const ADMINISTRATORS: &str = "S-1-5-32-544";
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
const CHANGES: u32 = 0x0000_0002
    | 0x0000_0004
    | 0x0000_0010
    | 0x0000_0040
    | 0x0000_0100
    | 0x0001_0000
    | 0x0004_0000
    | 0x0008_0000
    | 0x1000_0000
    | 0x4000_0000;

const REPLACES: u32 = 0x0000_0040 | 0x0001_0000 | 0x0004_0000 | 0x0008_0000 | 0x1000_0000;

pub(super) struct Descriptor(PSECURITY_DESCRIPTOR);

unsafe impl Send for Descriptor {}
unsafe impl Sync for Descriptor {}

impl std::fmt::Debug for Descriptor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Descriptor")
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        free(self.0.0);
    }
}

fn free(memory: *mut std::ffi::c_void) {
    if !unsafe { LocalFree(Some(HLOCAL(memory))) }.0.is_null() {
        let error = OsError::from_thread();
        tracing::warn!(%error, "free a security descriptor");
    }
}

impl Descriptor {
    pub(super) fn parse(definition: &str) -> Result<Self, OsError> {
        let definition = wide(definition);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(definition.as_ptr()),
                SDDL_REVISION_1,
                &raw mut descriptor,
                None,
            )
        }?;
        Ok(Self(descriptor))
    }

    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>())
                .expect("invariant: security attributes fit in u32"),
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }

    pub(super) const fn raw(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }

    pub(super) fn protect(&self, path: &Path) -> Result<(), OsError> {
        let path = wide(path);
        unsafe {
            SetFileSecurityW(
                PCWSTR(path.as_ptr()),
                OBJECT_SECURITY_INFORMATION(
                    OWNER_SECURITY_INFORMATION.0
                        | DACL_SECURITY_INFORMATION.0
                        | PROTECTED_DACL_SECURITY_INFORMATION.0,
                ),
                self.0,
            )
        }
        .ok()
    }
}

pub(super) struct Sid(PSID);

impl Sid {
    pub(super) fn parse(text: &str) -> Result<Self, OsError> {
        let text = wide(text);
        let mut sid = PSID::default();
        unsafe { ConvertStringSidToSidW(PCWSTR(text.as_ptr()), &raw mut sid) }?;
        Ok(Self(sid))
    }

    pub(super) const fn raw(&self) -> PSID {
        self.0
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        free(self.0.0);
    }
}

pub(super) fn sid_text(sid: PSID) -> Result<String, OsError> {
    let mut text = PWSTR::null();
    unsafe { ConvertSidToStringSidW(sid, &raw mut text) }?;
    let sid = read(text);
    free(text.0.cast());
    Ok(sid)
}

pub(super) fn owner(pipe: BorrowedHandle<'_>) -> Result<String, OsError> {
    let mut sid = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            HANDLE(pipe.as_raw_handle()),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&raw mut sid),
            None,
            None,
            None,
            Some(&raw mut descriptor),
        )
    }
    .ok()?;
    let _descriptor = Descriptor(descriptor);
    sid_text(sid)
}

fn administrative(sid: &str) -> bool {
    [SYSTEM, ADMINISTRATORS, TRUSTED_INSTALLER].contains(&sid)
}

pub(super) fn first_open_ancestor(path: &Path) -> Result<Option<PathBuf>, OsError> {
    for place in path.ancestors() {
        let root = place.parent().is_none();
        let changes = if root { REPLACES } else { CHANGES };
        if !only_administrators(place, changes)? {
            return Ok(Some(place.to_owned()));
        }
    }
    Ok(None)
}

fn only_administrators(path: &Path, changes: u32) -> Result<bool, OsError> {
    let path = wide(path);
    let mut sid = PSID::default();
    let mut list: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(path.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&raw mut sid),
            None,
            Some(&raw mut list),
            None,
            &raw mut descriptor,
        )
    }
    .ok()?;
    let _descriptor = Descriptor(descriptor);
    if list.is_null() || !administrative(&sid_text(sid)?) {
        return Ok(false);
    }
    for index in 0..u32::from(unsafe { (*list).AceCount }) {
        let mut entry = std::ptr::null_mut();
        unsafe { GetAce(list, index, &raw mut entry) }?;
        let header = unsafe { *entry.cast::<ACE_HEADER>() };
        if u32::from(header.AceType) == ACCESS_DENIED_ACE_TYPE
            || u32::from(header.AceFlags) & INHERIT_ONLY_ACE.0 != 0
        {
            continue;
        }
        if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE {
            return Ok(false);
        }
        let allowed = entry.cast::<ACCESS_ALLOWED_ACE>();
        let mask = unsafe { (*allowed).Mask };
        let holder = PSID(unsafe { &raw mut (*allowed).SidStart }.cast());
        if mask & changes != 0 && !administrative(&sid_text(holder)?) {
            return Ok(false);
        }
    }
    Ok(true)
}
