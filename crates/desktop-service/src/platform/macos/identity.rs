use super::{places, running::CodeHash};
use crate::ipc::{Account, SessionId};
use objc2_core_foundation::{CFData, CFDictionary, CFRetained, CFString, CFType, CFURL};
use objc2_security::{
    SecCSFlags, SecCode, SecRequirement, SecStaticCode, kSecCSCheckAllArchitectures,
    kSecCSStrictValidate, kSecCodeInfoUnique, kSecGuestAttributeAudit,
};
use std::{
    os::fd::{AsRawFd as _, BorrowedFd},
    path::{Path, PathBuf},
    ptr::NonNull,
};

const LOCAL_LEVEL: libc::c_int = 0;
const LOCAL_PEER_TOKEN: libc::c_int = 6;
const EVERYTHING: SecCSFlags = SecCSFlags(kSecCSCheckAllArchitectures | kSecCSStrictValidate);
const PLAIN: SecCSFlags = SecCSFlags(0);

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("read who is on the other end of a desktop connection")]
    Token(#[source] std::io::Error),
    #[error("{step} for process {process} (status {status})")]
    Process {
        step: &'static str,
        process: u32,
        status: i32,
    },
    #[error("{step} for {path} (status {status})")]
    File {
        step: &'static str,
        path: PathBuf,
        status: i32,
    },
    #[error("{0} cannot be named by a file URL")]
    Unnameable(PathBuf),
    #[error("the signer of the desktop app is not a code requirement (status {status})")]
    Requirement { status: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    Helper,
    Administrator,
    Stranger,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Caller([u32; 8]);

impl Caller {
    pub(super) fn of(stream: BorrowedFd<'_>) -> Result<Self, IdentityError> {
        let mut token = [0_u32; 8];
        let mut length = libc::socklen_t::try_from(size_of_val(&token))
            .expect("invariant: an audit token fits a socket option");
        let read = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                LOCAL_LEVEL,
                LOCAL_PEER_TOKEN,
                token.as_mut_ptr().cast(),
                &raw mut length,
            )
        };
        if read == 0 {
            Ok(Self(token))
        } else {
            Err(IdentityError::Token(std::io::Error::last_os_error()))
        }
    }

    pub(super) const fn token(&self) -> *const [u32; 8] {
        &raw const self.0
    }

    pub(super) const fn user(self) -> u32 {
        self.0[1]
    }

    pub(super) const fn process(self) -> u32 {
        self.0[5]
    }

    pub(super) fn account(self) -> Account {
        Account::new(self.user().to_string())
    }

    pub(super) fn session(self) -> SessionId {
        SessionId::new(self.0[6].to_string())
    }

    fn code(self) -> Result<CFRetained<SecCode>, IdentityError> {
        let bytes: Vec<u8> = self.0.iter().flat_map(|word| word.to_ne_bytes()).collect();
        let token = CFData::from_bytes(&bytes);
        let key: &CFString = unsafe { kSecGuestAttributeAudit };
        let attributes = CFDictionary::from_slices(&[key], &[&*token]);
        let mut code: *mut SecCode = std::ptr::null_mut();
        let status = unsafe {
            SecCode::copy_guest_with_attributes(
                None,
                Some(attributes.as_opaque()),
                PLAIN,
                NonNull::from(&mut code),
            )
        };
        self.found("find the running program", status, code)
    }

    fn found<T: objc2_core_foundation::Type>(
        self,
        step: &'static str,
        status: i32,
        pointer: *mut T,
    ) -> Result<CFRetained<T>, IdentityError> {
        match NonNull::new(pointer) {
            Some(found) if status == 0 => Ok(unsafe { CFRetained::from_raw(found) }),
            _ => Err(IdentityError::Process {
                step,
                process: self.process(),
                status,
            }),
        }
    }

    fn installed_at(self, code: &SecCode) -> Result<PathBuf, IdentityError> {
        let mut file: *const SecStaticCode = std::ptr::null();
        let status = unsafe { SecCode::copy_static_code(code, PLAIN, NonNull::from(&mut file)) };
        let file = self.found("find the program file", status, file.cast_mut())?;
        let mut url: *const CFURL = std::ptr::null();
        let status = unsafe { SecCode::copy_path(&file, PLAIN, NonNull::from(&mut url)) };
        let url = self.found("find the program path", status, url.cast_mut())?;
        url.to_file_path().ok_or_else(|| IdentityError::Process {
            step: "read the program path",
            process: self.process(),
            status: 0,
        })
    }

    pub(super) fn standing(self) -> Result<Standing, IdentityError> {
        let code = self.code()?;
        let signer = Requirement::of_our_app()?;
        let intact = unsafe { code.check_validity(PLAIN, Some(&signer.0)) } == 0;
        Ok(if intact && self.installed_at(&code)? == places::app() {
            Standing::Helper
        } else if self.user() == 0 {
            Standing::Administrator
        } else {
            Standing::Stranger
        })
    }
}

#[derive(Debug)]
pub struct Requirement(CFRetained<SecRequirement>);

impl Requirement {
    pub fn parse(text: &str) -> Result<Self, IdentityError> {
        let mut requirement: *mut SecRequirement = std::ptr::null_mut();
        let status = unsafe {
            SecRequirement::create_with_string(
                &CFString::from_str(text),
                PLAIN,
                NonNull::from(&mut requirement),
            )
        };
        match NonNull::new(requirement) {
            Some(requirement) if status == 0 => {
                Ok(Self(unsafe { CFRetained::from_raw(requirement) }))
            }
            _ => Err(IdentityError::Requirement { status }),
        }
    }

    pub(super) fn of_our_app() -> Result<Self, IdentityError> {
        let ours = format!("identifier \"{}\"", places::BUNDLE_ID);
        Self::parse(
            &option_env!("ARTISAN_DESKTOP_REQUIREMENT")
                .map_or_else(|| ours.clone(), |signer| format!("{ours} and ({signer})")),
        )
    }

    pub(super) fn of(program: &Path) -> Result<(Self, String), IdentityError> {
        let code = file_code(program)?;
        let failed = |step, status| IdentityError::File {
            step,
            path: program.to_owned(),
            status,
        };
        let mut requirement: *mut SecRequirement = std::ptr::null_mut();
        let status = unsafe {
            SecCode::copy_designated_requirement(&code, PLAIN, NonNull::from(&mut requirement))
        };
        let requirement = NonNull::new(requirement)
            .filter(|_| status == 0)
            .ok_or_else(|| failed("read the signature", status))?;
        let requirement = unsafe { CFRetained::from_raw(requirement) };
        let mut text: *const CFString = std::ptr::null();
        let status = unsafe { requirement.copy_string(PLAIN, NonNull::from(&mut text)) };
        let text = NonNull::new(text.cast_mut())
            .filter(|_| status == 0)
            .ok_or_else(|| failed("write down the signature", status))?;
        let text = unsafe { CFRetained::from_raw(text) }.to_string();
        Ok((Self(requirement), text))
    }

    pub(super) fn check(&self, program: &Path) -> Result<(), IdentityError> {
        let code = file_code(program)?;
        let status = unsafe { code.check_validity(EVERYTHING, Some(&self.0)) };
        if status == 0 {
            Ok(())
        } else {
            Err(IdentityError::File {
                step: "check the signature",
                path: program.to_owned(),
                status,
            })
        }
    }
}

pub(super) fn code_hash(program: &Path) -> Result<CodeHash, IdentityError> {
    let code = file_code(program)?;
    let failed = |status| IdentityError::File {
        step: "read the code hash",
        path: program.to_owned(),
        status,
    };
    let status = unsafe { code.check_validity(EVERYTHING, None) };
    if status != 0 {
        return Err(failed(status));
    }
    let mut details: *const CFDictionary = std::ptr::null();
    let status =
        unsafe { SecCode::copy_signing_information(&code, PLAIN, NonNull::from(&mut details)) };
    let details = NonNull::new(details.cast_mut())
        .filter(|_| status == 0)
        .ok_or_else(|| failed(status))?;
    let details = unsafe { CFRetained::from_raw(details) };
    let details = unsafe { details.cast_unchecked::<CFString, CFType>() };
    details
        .get(unsafe { kSecCodeInfoUnique })
        .and_then(|hash| hash.downcast::<CFData>().ok())
        .and_then(|hash| hash.to_vec().try_into().ok())
        .ok_or_else(|| failed(status))
}

fn file_code(program: &Path) -> Result<CFRetained<SecStaticCode>, IdentityError> {
    let url = CFURL::from_file_path(program)
        .ok_or_else(|| IdentityError::Unnameable(program.to_owned()))?;
    let mut code: *const SecStaticCode = std::ptr::null();
    let status = unsafe { SecStaticCode::create_with_path(&url, PLAIN, NonNull::from(&mut code)) };
    match NonNull::new(code.cast_mut()) {
        Some(code) if status == 0 => Ok(unsafe { CFRetained::from_raw(code) }),
        _ => Err(IdentityError::File {
            step: "open the signature",
            path: program.to_owned(),
            status,
        }),
    }
}
