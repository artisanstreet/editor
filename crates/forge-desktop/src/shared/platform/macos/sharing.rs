use super::modes::{finish, run_app};
use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::{
    DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::NSObject, sel,
};
use objc2_app_kit::{
    NSAlert, NSAlertSecondButtonReturn, NSApplication, NSApplicationActivationPolicy,
    NSBackingStoreType, NSButton, NSFont, NSModalResponse, NSPanel, NSScreen, NSStatusWindowLevel,
    NSTextField, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use std::{io::BufRead as _, process::ExitCode};

const STOPPED: u8 = 0;
const HELPER_LEFT: u8 = 3;
const GAP: f64 = 8.0;
const PANEL: NSSize = NSSize {
    width: 330.0,
    height: 44.0,
};

pub(super) fn viewers(count: usize) -> String {
    if count == 1 {
        "1 viewer can see this screen".to_owned()
    } else {
        format!("{count} viewers can see this screen")
    }
}

pub(super) fn in_front(marker: MainThreadMarker) {
    let app = NSApplication::sharedApplication(marker);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.activate();
}

pub(super) fn run_beside_system_prompts(
    marker: MainThreadMarker,
    alert: &NSAlert,
) -> NSModalResponse {
    let window = MainThreadBound::new(alert.window(), marker);
    DispatchQueue::main().exec_async(move || {
        let marker =
            MainThreadMarker::new().expect("invariant: the main queue runs on the main thread");
        let window = window.get(marker);
        let area = window
            .screen()
            .map_or(NSRect::ZERO, |screen| screen.visibleFrame());
        let left = area.origin.x + (area.size.width / 2.0 - window.frame().size.width) / 2.0;
        window.setLevel(NSStatusWindowLevel);
        window.setFrameTopLeftPoint(NSPoint::new(left, area.origin.y + area.size.height - GAP));
        window.orderFrontRegardless();
    });
    alert.runModal()
}

pub(super) fn ask(marker: MainThreadMarker, name: &str) -> ExitCode {
    in_front(marker);
    let alert = NSAlert::new(marker);
    alert.setMessageText(&NSString::from_str(&format!(
        "Let {name} see and control this Mac?"
    )));
    alert.setInformativeText(ns_string!(
        "They can use the keyboard, pointer and clipboard until you choose Stop Sharing."
    ));
    alert.addButtonWithTitle(ns_string!("Decline"));
    alert.addButtonWithTitle(ns_string!("Allow"));
    if run_beside_system_prompts(marker, &alert) == NSAlertSecondButtonReturn {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Retained<NSTextField>]
    #[name = "ArtisanSharingIndicator"]
    struct Indicator;

    impl Indicator {
        #[unsafe(method(stopSharing:))]
        fn stop_sharing(&self, _sender: Option<&NSObject>) {
            finish(STOPPED);
        }
    }
);

impl Indicator {
    fn new(marker: MainThreadMarker, label: Retained<NSTextField>) -> Retained<Self> {
        let this = Self::alloc(marker).set_ivars(label);
        unsafe { msg_send![super(this), init] }
    }
}

fn panel(marker: MainThreadMarker) -> Retained<NSPanel> {
    let area = NSScreen::mainScreen(marker).map_or(NSRect::ZERO, |screen| screen.visibleFrame());
    let place = NSPoint::new(
        area.origin.x + (area.size.width - PANEL.width) / 2.0,
        area.origin.y + area.size.height - PANEL.height - GAP,
    );
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(marker),
        NSRect::new(place, PANEL),
        NSWindowStyleMask::NonactivatingPanel
            | NSWindowStyleMask::HUDWindow
            | NSWindowStyleMask::UtilityWindow
            | NSWindowStyleMask::Titled
            | NSWindowStyleMask::FullSizeContentView,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setTitlebarAppearsTransparent(true);
    panel.setLevel(NSStatusWindowLevel);
    panel.setHidesOnDeactivate(false);
    panel.setMovableByWindowBackground(true);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    panel
}

fn follow(marker: MainThreadMarker) -> std::io::Result<Retained<NSPanel>> {
    let label = NSTextField::labelWithString(ns_string!(""), marker);
    label.setFont(Some(&NSFont::systemFontOfSize(13.0)));
    label.setFrame(NSRect::new(
        NSPoint::new(14.0, 13.0),
        NSSize::new(200.0, 18.0),
    ));
    let indicator = Indicator::new(marker, label.clone());
    let stop = unsafe {
        NSButton::buttonWithTitle_target_action(
            ns_string!("Stop Sharing"),
            Some(&indicator),
            Some(sel!(stopSharing:)),
            marker,
        )
    };
    stop.setFrame(NSRect::new(
        NSPoint::new(212.0, 7.0),
        NSSize::new(110.0, 30.0),
    ));
    let panel = panel(marker);
    let content = panel
        .contentView()
        .expect("invariant: a new panel has a content view");
    content.addSubview(&label);
    content.addSubview(&stop);
    let indicator = MainThreadBound::new(indicator, marker);
    std::thread::Builder::new()
        .name("sharing-count".to_owned())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let count = line
                    .map_err(|error| error.to_string())
                    .and_then(|line| line.parse().map_err(|error| format!("{error}")));
                match count {
                    Ok(count) => indicator.get_on_main(|indicator| {
                        indicator
                            .ivars()
                            .setStringValue(&NSString::from_str(&viewers(count)));
                    }),
                    Err(error) => {
                        tracing::warn!(error, "read how many viewers there are");
                        break;
                    }
                }
            }
            finish(HELPER_LEFT);
        })?;
    Ok(panel)
}

pub(super) fn show(marker: MainThreadMarker) -> std::io::Result<ExitCode> {
    let panel = follow(marker)?;
    panel.orderFrontRegardless();
    Ok(run_app(marker, NSApplicationActivationPolicy::Accessory))
}
