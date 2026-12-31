use super::{
    modes::fresh_grants,
    permissions::{ControlName, Grant, Grants, SystemVersion},
    sharing::{in_front, run_beside_system_prompts},
};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertThirdButtonReturn,
    NSWorkspace,
};
use objc2_application_services::{AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{CFBoolean, CFDictionary};
use objc2_core_graphics::CGRequestScreenCaptureAccess;
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};
use std::process::{Command, ExitCode};

const PRIVACY: &str = "x-apple.systempreferences:com.apple.preference.security";
const SCREEN: &str = "?Privacy_ScreenCapture";
const CONTROL: &str = "?Privacy_Accessibility";
const SHARING: &str = "x-apple.systempreferences:com.apple.Sharing-Settings.extension";
const LOGIN_WINDOW: &str = "Artisan shows the login window and types there itself. Some macOS versions ignore that typing, and Artisan then says that the login window can only be viewed. If you see that, you can turn on Apple's Screen Sharing and sign in with a Screen Sharing app instead. Artisan never turns it on for you. While it is on, anyone you allow there can connect to this Mac over the network with their password.";
const WINDOW_PICKER: &str = "When someone connects, macOS asks whether Artisan Remote Desktop may bypass the window picker, and it can ask again later. Choose Allow.";
const REMOTE_DESKTOP: &str = "macOS also has a Remote Desktop list under Privacy & Security. It does not tell apps whether they are allowed there, so check it yourself: if Artisan Remote Desktop is listed, turn it on.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    ScreenRecording,
    Control(ControlName),
    Finished,
}

pub(super) fn next_step(grants: Grants, name: ControlName) -> Step {
    match (grants.screen_recording, grants.control) {
        (Grant::Missing, _) => Step::ScreenRecording,
        (Grant::Given, Grant::Missing) => Step::Control(name),
        (Grant::Given, Grant::Given) => Step::Finished,
    }
}

struct Page {
    title: &'static str,
    text: String,
    settings: String,
}

fn page(step: Step) -> Page {
    match step {
        Step::ScreenRecording => Page {
            title: "Let Artisan show this screen",
            text: "Open Screen & System Audio Recording and turn on Artisan Remote Desktop. If it is not listed, add it with the + button. Then come back and choose Check Again.".to_owned(),
            settings: format!("{PRIVACY}{SCREEN}"),
        },
        Step::Control(name) => Page {
            title: "Let Artisan use the keyboard and pointer",
            text: format!("{} Then come back and choose Check Again.", name.steps()),
            settings: match name {
                ControlName::Accessibility | ControlName::DeviceControl => {
                    format!("{PRIVACY}{CONTROL}")
                }
                ControlName::OverrideProtections => PRIVACY.to_owned(),
            },
        },
        Step::Finished => Page {
            title: "Artisan can show and control this Mac",
            text: format!("You can use this Mac from Artisan Editor. {WINDOW_PICKER} {REMOTE_DESKTOP}"),
            settings: PRIVACY.to_owned(),
        },
    }
}

fn forget_unusable_grant(step: Step) {
    let service = match step {
        Step::ScreenRecording => "ScreenCapture",
        Step::Control(_) => "Accessibility",
        Step::Finished => return,
    };
    let Some(app) = NSBundle::mainBundle().bundleIdentifier() else {
        tracing::warn!("find the app whose old permission should be forgotten");
        return;
    };
    match Command::new("/usr/bin/tccutil")
        .args(["reset", service, &app.to_string()])
        .output()
    {
        Ok(output) if output.status.success() => {}
        Ok(output) => {
            tracing::warn!(service, status = %output.status, "forget an old macOS permission");
        }
        Err(error) => tracing::warn!(service, %error, "forget an old macOS permission"),
    }
}

fn ask_macos(step: Step) {
    let allowed = match step {
        Step::ScreenRecording => CGRequestScreenCaptureAccess(),
        Step::Control(_) => {
            let prompt = CFDictionary::from_slices(
                &[unsafe { kAXTrustedCheckOptionPrompt }],
                &[CFBoolean::new(true)],
            );
            unsafe { AXIsProcessTrustedWithOptions(Some(prompt.as_opaque())) }
        }
        Step::Finished => true,
    };
    tracing::info!(?step, allowed, "asked macOS for a permission");
}

fn open_settings(address: &str) {
    let opened = NSURL::URLWithString(&NSString::from_str(address))
        .is_some_and(|address| NSWorkspace::sharedWorkspace().openURL(&address));
    if !opened {
        tracing::warn!(address, "open System Settings");
    }
}

fn show_app() {
    let app = NSBundle::mainBundle().bundleURL();
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[app]));
}

fn explain_login_window(marker: MainThreadMarker) {
    in_front(marker);
    let alert = NSAlert::new(marker);
    alert.setMessageText(&NSString::from_str("Signing in at the login window"));
    alert.setInformativeText(&NSString::from_str(LOGIN_WINDOW));
    for button in ["Leave Screen Sharing Alone", "Open Sharing Settings"] {
        alert.addButtonWithTitle(&NSString::from_str(button));
    }
    if run_beside_system_prompts(marker, &alert) == NSAlertSecondButtonReturn {
        open_settings(SHARING);
    }
}

pub(super) fn guide_when_incomplete(marker: MainThreadMarker) -> ExitCode {
    if fresh_grants().unwrap_or_else(Grants::now).complete() {
        ExitCode::SUCCESS
    } else {
        guide(marker)
    }
}

pub(super) fn guide(marker: MainThreadMarker) -> ExitCode {
    let name = ControlName::on(SystemVersion::current());
    let mut asked = None;
    loop {
        in_front(marker);
        let step = next_step(fresh_grants().unwrap_or_else(Grants::now), name);
        let page = page(step);
        let alert = NSAlert::new(marker);
        alert.setMessageText(&NSString::from_str(page.title));
        alert.setInformativeText(&NSString::from_str(&page.text));
        let buttons: &[&str] = if step == Step::Finished {
            &["Done", "Open Settings", "Login Window…"]
        } else {
            &[
                "Open Settings",
                "Check Again",
                "Show App in Finder",
                "Later",
            ]
        };
        for button in buttons {
            alert.addButtonWithTitle(&NSString::from_str(button));
        }
        let chosen = run_beside_system_prompts(marker, &alert);
        match step {
            Step::Finished => {
                if chosen == NSAlertSecondButtonReturn {
                    open_settings(&page.settings);
                } else if chosen == NSAlertThirdButtonReturn {
                    explain_login_window(marker);
                }
                return ExitCode::SUCCESS;
            }
            Step::ScreenRecording | Step::Control(_) => {
                if chosen == NSAlertFirstButtonReturn {
                    if asked != Some(step) {
                        forget_unusable_grant(step);
                        ask_macos(step);
                        asked = Some(step);
                    }
                    open_settings(&page.settings);
                } else if chosen == NSAlertThirdButtonReturn {
                    show_app();
                } else if chosen != NSAlertSecondButtonReturn {
                    return ExitCode::from(1);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/macos/setup.rs"]
mod tests;
