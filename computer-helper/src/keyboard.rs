use platform_macos::input::input_source;
use std::time::Duration;
use tokio::sync::{Mutex, MutexGuard};

const REST: Duration = Duration::from_millis(120);

static TYPING: Mutex<()> = Mutex::const_new(());

#[derive(Debug, thiserror::Error)]
enum KeyboardError {
    #[error("ask macOS for its keyboards in time")]
    Busy,
    #[error("select a keyboard: macOS answered {0}")]
    Refused(i32),
}

#[derive(Debug)]
pub struct PlainKeyboard {
    before: Option<sources::Source>,
    _typing: MutexGuard<'static, ()>,
}

impl PlainKeyboard {
    pub async fn hold() -> Self {
        let typing = TYPING.lock().await;
        let before = match converting() {
            Ok(before) => before,
            Err(error) => {
                eprintln!("type without the converting keyboard: {error}");
                None
            }
        };
        if before.is_some() {
            tokio::time::sleep(REST).await;
        }
        Self {
            before,
            _typing: typing,
        }
    }

    pub async fn release(self) {
        if self.before.is_some() {
            tokio::time::sleep(REST).await;
        }
    }
}

impl Drop for PlainKeyboard {
    fn drop(&mut self) {
        let Some(before) = self.before.take() else {
            return;
        };
        let restored =
            input_source::run(move || before.select()).unwrap_or(Err(KeyboardError::Busy));
        if let Err(error) = restored {
            eprintln!("give the person's keyboard back: {error}");
        }
    }
}

fn converting() -> Result<Option<sources::Source>, KeyboardError> {
    input_source::run(|| {
        let Some(current) = sources::current().filter(|current| !current.is_plain()) else {
            return Ok(None);
        };
        let Some(plain) = sources::plain() else {
            return Ok(None);
        };
        plain.select().map(|()| Some(current))
    })
    .unwrap_or(Err(KeyboardError::Busy))
}

#[expect(
    unsafe_code,
    reason = "macOS only offers its keyboards through a C interface"
)]
mod sources {
    use super::KeyboardError;
    use std::{ffi::c_void, ptr::NonNull};

    type Pointer = *const c_void;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyInputSourceType: Pointer;
        static kTISTypeKeyboardLayout: Pointer;
        fn TISCopyCurrentKeyboardInputSource() -> Pointer;
        fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> Pointer;
        fn TISGetInputSourceProperty(source: Pointer, key: Pointer) -> Pointer;
        fn TISSelectInputSource(source: Pointer) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFEqual(one: Pointer, other: Pointer) -> u8;
        fn CFRelease(object: Pointer);
    }

    #[derive(Debug)]
    pub(super) struct Source(NonNull<c_void>);

    unsafe impl Send for Source {}

    impl Source {
        fn owned(pointer: Pointer) -> Option<Self> {
            NonNull::new(pointer.cast_mut()).map(Self)
        }

        pub(super) fn is_plain(&self) -> bool {
            unsafe {
                let kind = TISGetInputSourceProperty(self.0.as_ptr(), kTISPropertyInputSourceType);
                !kind.is_null() && CFEqual(kind, kTISTypeKeyboardLayout) != 0
            }
        }

        pub(super) fn select(&self) -> Result<(), KeyboardError> {
            match unsafe { TISSelectInputSource(self.0.as_ptr()) } {
                0 => Ok(()),
                refusal => Err(KeyboardError::Refused(refusal)),
            }
        }
    }

    impl Drop for Source {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0.as_ptr()) }
        }
    }

    pub(super) fn current() -> Option<Source> {
        Source::owned(unsafe { TISCopyCurrentKeyboardInputSource() })
    }

    pub(super) fn plain() -> Option<Source> {
        Source::owned(unsafe { TISCopyCurrentASCIICapableKeyboardLayoutInputSource() })
    }
}
