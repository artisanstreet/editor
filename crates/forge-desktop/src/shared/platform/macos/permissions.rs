use objc2_application_services::AXIsProcessTrusted;
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::NSProcessInfo;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Grant {
    Given,
    Missing,
}

impl Grant {
    const fn from_answer(given: bool) -> Self {
        if given { Self::Given } else { Self::Missing }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Grants {
    pub(super) screen_recording: Grant,
    pub(super) control: Grant,
}

impl Grants {
    pub(super) fn now() -> Self {
        Self {
            screen_recording: screen_recording(),
            control: control(),
        }
    }

    pub(super) fn complete(self) -> bool {
        self.screen_recording == Grant::Given && self.control == Grant::Given
    }
}

pub(super) fn screen_recording() -> Grant {
    Grant::from_answer(CGPreflightScreenCaptureAccess())
}

pub(super) fn control() -> Grant {
    Grant::from_answer(unsafe { AXIsProcessTrusted() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SystemVersion {
    pub(super) major: isize,
    pub(super) minor: isize,
}

impl SystemVersion {
    pub(super) fn current() -> Self {
        let version = NSProcessInfo::processInfo().operatingSystemVersion();
        Self {
            major: version.majorVersion,
            minor: version.minorVersion,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ControlName {
    Accessibility,
    DeviceControl,
    OverrideProtections,
}

impl ControlName {
    pub(super) fn on(version: SystemVersion) -> Self {
        if version
            < (SystemVersion {
                major: 27,
                minor: 0,
            })
        {
            Self::Accessibility
        } else if version
            < (SystemVersion {
                major: 27,
                minor: 3,
            })
        {
            Self::DeviceControl
        } else {
            Self::OverrideProtections
        }
    }

    pub(super) const fn steps(self) -> &'static str {
        match self {
            Self::Accessibility => {
                "Open Accessibility and turn on Remote Desktops for Artisan Editor. If it is not listed, add it with the + button."
            }
            Self::DeviceControl => {
                "Open Device Control and Data Access and turn on Remote Desktops for Artisan Editor. If it is not listed, add it with the + button."
            }
            Self::OverrideProtections => {
                "Open System & App Protection Override, choose Override System Protections, and add Remote Desktops for Artisan Editor with the + button."
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/macos/permissions.rs"]
mod tests;
