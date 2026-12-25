use super::pad::{Pad, Resident};
use crate::{
    ipc::{Account, ScreenSession, Seat, SessionId, SessionScene},
    platform::Sessions,
};
use dispatch2::DispatchQueue;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, ConcreteType,
};
use objc2_io_kit::{
    IONotificationPort, IORegistryEntryCreateCFProperty, IORegistryEntryFromPath,
    IORegistryGetRootEntry, IOServiceAddInterestNotification, io_object_t, io_service_t,
    kIOMainPortDefault,
};
use std::{ffi::c_void, sync::Arc, time::Duration};
use tokio::sync::Notify;

const RECHECK: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum ConsoleError {
    #[error("macOS does not say who is at the screen")]
    Registry,
    #[error("watch who is at the screen (status {0})")]
    Watch(i32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleUser {
    pub session: SessionId,
    pub account: Account,
    pub at_the_screen: bool,
    pub signed_in: bool,
    pub locked: bool,
}

#[must_use]
pub fn seat_of(users: &[ConsoleUser], residents: &[Resident]) -> Seat {
    let showing = |id: &SessionId, scene| {
        if residents.iter().any(|resident| resident.session == *id) {
            Seat::Showing(ScreenSession {
                id: id.clone(),
                scene,
            })
        } else {
            Seat::Changing
        }
    };
    match users.iter().find(|user| user.at_the_screen) {
        Some(user) if user.signed_in => {
            let account = user.account.clone();
            showing(
                &user.session,
                if user.locked {
                    SessionScene::Locked { account }
                } else {
                    SessionScene::Active { account }
                },
            )
        }
        Some(user)
            if residents
                .iter()
                .any(|resident| resident.session == user.session) =>
        {
            showing(&user.session, SessionScene::SignIn)
        }
        Some(_) | None => residents
            .iter()
            .rfind(|resident| {
                resident.account == Account::new("0")
                    && !users.iter().any(|user| user.session == resident.session)
            })
            .map_or(Seat::Changing, |resident| {
                showing(&resident.session, SessionScene::SignIn)
            }),
    }
}

fn read<T: ConcreteType>(
    entry: &CFDictionary<CFString, CFType>,
    key: &str,
) -> Option<CFRetained<T>> {
    entry
        .get(&CFString::from_str(key))
        .and_then(|value| value.downcast::<T>().ok())
}

fn flag(entry: &CFDictionary<CFString, CFType>, key: &str) -> bool {
    read::<CFBoolean>(entry, key).is_some_and(|value| value.as_bool())
}

fn property(name: &str) -> Option<CFRetained<CFType>> {
    let root = IORegistryGetRootEntry(unsafe { kIOMainPortDefault });
    unsafe { IORegistryEntryCreateCFProperty(root, Some(&CFString::from_str(name)), None, 0) }
}

fn users() -> Result<Vec<ConsoleUser>, ConsoleError> {
    let screen_locked = property("IOConsoleLocked")
        .and_then(|value| value.downcast::<CFBoolean>().ok())
        .is_some_and(|value| value.as_bool());
    let list = property("IOConsoleUsers")
        .and_then(|value| value.downcast::<CFArray>().ok())
        .ok_or(ConsoleError::Registry)?;
    let list = unsafe { list.cast_unchecked::<CFType>() };
    Ok(list
        .iter()
        .filter_map(|entry| entry.downcast::<CFDictionary>().ok())
        .filter_map(|entry| {
            let entry = unsafe { entry.cast_unchecked::<CFString, CFType>() };
            let number = |key| read::<CFNumber>(entry, key).and_then(|number| number.as_i64());
            let at_the_screen = flag(entry, "kCGSSessionOnConsoleKey");
            Some(ConsoleUser {
                session: SessionId::new(number("kCGSSessionAuditIDKey")?.to_string()),
                account: Account::new(number("kCGSSessionUserIDKey")?.to_string()),
                at_the_screen,
                signed_in: flag(entry, "kCGSessionLoginDoneKey")
                    && read::<CFString>(entry, "kCGSSessionUserNameKey").is_some(),
                locked: flag(entry, "CGSSessionScreenIsLocked") || (at_the_screen && screen_locked),
            })
        })
        .collect())
}

fn registry_name<const LENGTH: usize>(name: &[u8]) -> [i8; LENGTH] {
    let mut filled = [0; LENGTH];
    for (slot, byte) in filled.iter_mut().zip(name) {
        *slot = byte.cast_signed();
    }
    filled
}

pub(crate) fn signed_in_accounts() -> Result<Vec<Account>, ConsoleError> {
    Ok(users()?
        .into_iter()
        .filter(|user| user.signed_in)
        .map(|user| user.account)
        .collect())
}

unsafe extern "C-unwind" fn console_changed(
    changed: *mut c_void,
    _service: io_service_t,
    _kind: u32,
    _argument: *mut c_void,
) {
    let changed: &Notify = unsafe { &*changed.cast() };
    changed.notify_one();
}

#[derive(Debug)]
pub struct Console {
    pad: Pad,
    changed: Arc<Notify>,
    last: Option<Seat>,
}

impl Console {
    pub(super) fn open(pad: Pad) -> Result<Self, ConsoleError> {
        let changed = pad.changed();
        let port = IONotificationPort::create(unsafe { kIOMainPortDefault });
        let queue = DispatchQueue::new("st.artisan.desktop.console", None);
        unsafe { IONotificationPort::set_dispatch_queue(port, Some(&queue)) };
        let mut interest = registry_name(b"IOConsoleSecurityInterest");
        let mut root = registry_name(b"IOService:/");
        let mut watching: io_object_t = 0;
        let status = unsafe {
            IOServiceAddInterestNotification(
                port,
                IORegistryEntryFromPath(kIOMainPortDefault, &raw mut root),
                &raw mut interest,
                Some(console_changed),
                Arc::into_raw(Arc::clone(&changed)).cast_mut().cast(),
                &raw mut watching,
            )
        };
        if status != 0 {
            return Err(ConsoleError::Watch(status));
        }
        users()?;
        Ok(Self {
            pad,
            changed,
            last: None,
        })
    }
}

impl Sessions for Console {
    type Error = ConsoleError;

    async fn next(&mut self) -> Result<Seat, ConsoleError> {
        loop {
            let seat = seat_of(&users()?, &self.pad.residents());
            if self.last.as_ref() != Some(&seat) {
                self.last = Some(seat.clone());
                return Ok(seat);
            }
            tokio::select! {
                () = self.changed.notified() => {}
                () = tokio::time::sleep(RECHECK) => {}
            }
        }
    }
}
