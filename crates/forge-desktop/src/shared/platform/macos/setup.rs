use super::{
    modes::{fresh_grants, leave_dialog},
    permissions::{ControlName, Grant, Grants, SystemVersion},
    sharing::{in_front, run_beside_system_prompts},
};
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertThirdButtonReturn,
    NSModalResponse, NSWorkspace,
};
use objc2_application_services::{AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{CFBoolean, CFDictionary};
use objc2_core_graphics::CGRequestScreenCaptureAccess;
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};
use std::{
    process::{Child, Command, ExitCode, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const LOOK: Duration = Duration::from_secs(1);
const MOVED_ON: NSModalResponse = 4100;
const PRIVACY: &str = "x-apple.systempreferences:com.apple.preference.security";
const SCREEN: &str = "?Privacy_ScreenCapture";
const CONTROL: &str = "?Privacy_Accessibility";
const SHARING: &str = "x-apple.systempreferences:com.apple.Sharing-Settings.extension";
const LOGIN_WINDOW: &str = "Artisan shows the login window and types there itself. Some macOS versions ignore that typing, and Artisan then says that the login window can only be viewed. If you see that, you can turn on Apple's Screen Sharing and sign in with a Screen Sharing app instead. Artisan never turns it on for you. While it is on, anyone you allow there can connect to this Mac over the network with their password.";
const WINDOW_PICKER: &str = "macOS may ask whether Remote Desktops for Artisan Editor may bypass the window picker now. Choose Allow. It can ask again later.";
const REMOTE_DESKTOP: &str = "macOS also has a Remote Desktop list under Privacy & Security. It does not tell apps whether they are allowed there, so check it yourself: if Remote Desktops for Artisan Editor is listed, turn it on.";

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
            text: "Open Screen & System Audio Recording and turn on Remote Desktops for Artisan Editor. If it is not listed, add it with the + button.".to_owned(),
            settings: format!("{PRIVACY}{SCREEN}"),
        },
        Step::Control(name) => Page {
            title: "Let Artisan use the keyboard and pointer",
            text: name.steps().to_owned(),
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

fn missing(grants: Grants, name: ControlName) -> impl Iterator<Item = Step> {
    [
        (grants.screen_recording, Step::ScreenRecording),
        (grants.control, Step::Control(name)),
    ]
    .into_iter()
    .filter(|(grant, _)| *grant == Grant::Missing)
    .map(|(_, step)| step)
}

fn ask_for_everything(grants: Grants, name: ControlName) {
    for step in missing(grants, name) {
        forget_unusable_grant(step);
        ask_macos(step);
    }
}

fn rehearse() -> Option<Child> {
    let started = std::env::current_exe().and_then(|program| {
        Command::new(program)
            .arg("rehearse")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
    });
    match started {
        Ok(child) => Some(child),
        Err(error) => {
            tracing::warn!(%error, "show this screen once so macOS asks about it now");
            None
        }
    }
}

struct Watch(Arc<AtomicBool>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn move_on_after(step: Step, name: ControlName) -> Watch {
    let answered = Arc::new(AtomicBool::new(false));
    let watch = Watch(Arc::clone(&answered));
    let started = std::thread::Builder::new()
        .name("permission-watch".to_owned())
        .spawn(move || {
            while !answered.load(Ordering::Relaxed) {
                std::thread::sleep(LOOK);
                if fresh_grants().is_some_and(|grants| next_step(grants, name) != step) {
                    leave_dialog(answered, MOVED_ON);
                    return;
                }
            }
        });
    if let Err(error) = started {
        tracing::warn!(%error, "watch for the permission");
    }
    watch
}

fn finish_rehearsal(rehearsal: Option<Child>) {
    if let Some(mut rehearsal) = rehearsal
        && let Err(error) = rehearsal.wait()
    {
        tracing::warn!(%error, "wait for the first picture");
    }
}

pub(super) fn guide(marker: MainThreadMarker) -> ExitCode {
    let name = ControlName::on(SystemVersion::current());
    ask_for_everything(fresh_grants().unwrap_or_else(Grants::now), name);
    let mut rehearsal = None;
    loop {
        in_front(marker);
        let grants = fresh_grants().unwrap_or_else(Grants::now);
        if grants.screen_recording == Grant::Given && rehearsal.is_none() {
            rehearsal = rehearse();
        }
        let step = next_step(grants, name);
        let page = page(step);
        let alert = NSAlert::new(marker);
        alert.setMessageText(&NSString::from_str(page.title));
        alert.setInformativeText(&NSString::from_str(&page.text));
        let buttons: &[&str] = if step == Step::Finished {
            &["Done", "Open Settings", "Login Window…"]
        } else {
            &["Open Settings", "Later", "Show App in Finder"]
        };
        for button in buttons {
            alert.addButtonWithTitle(&NSString::from_str(button));
        }
        let watch = (step != Step::Finished).then(|| move_on_after(step, name));
        let chosen = run_beside_system_prompts(marker, &alert);
        drop(watch);
        match step {
            Step::Finished => {
                if chosen == NSAlertSecondButtonReturn {
                    open_settings(&page.settings);
                } else if chosen == NSAlertThirdButtonReturn {
                    explain_login_window(marker);
                }
                finish_rehearsal(rehearsal);
                return ExitCode::SUCCESS;
            }
            Step::ScreenRecording | Step::Control(_) => {
                if chosen == NSAlertFirstButtonReturn {
                    open_settings(&page.settings);
                } else if chosen == NSAlertThirdButtonReturn {
                    show_app();
                } else if chosen != MOVED_ON {
                    finish_rehearsal(rehearsal);
                    return ExitCode::from(1);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/shared/platform/macos/setup.rs"]
mod tests;
