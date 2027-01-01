use super::{Macos, capture::rehearse, held, permissions::Grants, setup, sharing};
use crate::shared::run_helper;
use desktop_service::platform::macos::{LogError, keep_log, reside};
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventModifierFlags, NSEventType,
    NSModalResponse,
};
use objc2_foundation::NSPoint;
use std::{
    io::Write as _,
    process::{ExitCode, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

const USAGE: &str = "artisan-desktop-helper [session | setup | review | permissions | rehearse | sharing | ask NAME]";

static OUTCOME: AtomicU8 = AtomicU8::new(0);

#[derive(Debug, thiserror::Error)]
enum ModeError {
    #[error("usage: {USAGE}")]
    Usage,
    #[error("keep the desktop helper log")]
    Log(#[from] LogError),
    #[error("find the desktop helper program")]
    Program(#[source] std::io::Error),
    #[error("start the desktop helper")]
    Start(#[source] std::io::Error),
    #[error("print the permissions")]
    Print(#[source] std::io::Error),
    #[error("start the sharing indicator")]
    Sharing(#[source] std::io::Error),
}

pub(super) fn finish(outcome: u8) {
    OUTCOME.store(outcome, Ordering::Relaxed);
    DispatchQueue::main().exec_async(|| {
        let marker =
            MainThreadMarker::new().expect("invariant: the main queue runs on the main thread");
        let app = NSApplication::sharedApplication(marker);
        app.stop(None);
        nudge(&app);
    });
}

pub(super) fn leave_dialog(answered: Arc<AtomicBool>, response: NSModalResponse) {
    DispatchQueue::main().exec_async(move || {
        if answered.load(Ordering::Relaxed) {
            return;
        }
        let marker =
            MainThreadMarker::new().expect("invariant: the main queue runs on the main thread");
        let app = NSApplication::sharedApplication(marker);
        app.stopModalWithCode(response);
        nudge(&app);
    });
}

fn nudge(app: &NSApplication) {
    let nudge = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            NSPoint::ZERO,
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            0,
            0,
            0,
        );
    if let Some(nudge) = nudge {
        app.postEvent_atStart(&nudge, true);
    }
}

pub(super) fn run_app(marker: MainThreadMarker, policy: NSApplicationActivationPolicy) -> ExitCode {
    let app = NSApplication::sharedApplication(marker);
    app.setActivationPolicy(policy);
    app.run();
    ExitCode::from(OUTCOME.load(Ordering::Relaxed))
}

async fn show_once() -> u8 {
    match rehearse().await {
        Ok(()) => 0,
        Err(error) => {
            tracing::warn!(error = %diagnostics::chain(&error), "show this screen once");
            1
        }
    }
}

async fn share() -> u8 {
    match run_helper::<desktop_service::platform::Current, Macos>().await {
        Ok(()) => 0,
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "share the desktop");
            1
        }
    }
}

fn work(
    marker: MainThreadMarker,
    work: impl Future<Output = u8> + Send + 'static,
) -> Result<ExitCode, ModeError> {
    keep_log("helper")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(ModeError::Start)?;
    std::thread::Builder::new()
        .name("desktop-helper".to_owned())
        .spawn(move || {
            let outcome = runtime.block_on(work);
            runtime.shutdown_background();
            finish(outcome);
        })
        .map_err(ModeError::Start)?;
    Ok(run_app(marker, NSApplicationActivationPolicy::Prohibited))
}

fn stay() -> Result<ExitCode, ModeError> {
    keep_log("session")?;
    let program = std::env::current_exe().map_err(ModeError::Program)?;
    reside(program, held::let_go)
}

fn print_grants() -> Result<ExitCode, ModeError> {
    let grants =
        serde_json::to_string(&Grants::now()).map_err(|error| ModeError::Print(error.into()))?;
    writeln!(std::io::stdout(), "{grants}").map_err(ModeError::Print)?;
    Ok(ExitCode::SUCCESS)
}

fn asked_grants(output: &std::process::Output) -> Option<Grants> {
    match serde_json::from_slice(&output.stdout) {
        Ok(grants) => Some(grants),
        Err(error) => {
            tracing::warn!(status = %output.status, %error, "read the current permissions");
            None
        }
    }
}

pub(super) async fn ask_fresh_grants() -> Option<Grants> {
    let asked = async {
        let program = std::env::current_exe()?;
        tokio::process::Command::new(program)
            .arg("permissions")
            .stdin(Stdio::null())
            .output()
            .await
    };
    match asked.await {
        Ok(output) => asked_grants(&output),
        Err(error) => {
            tracing::warn!(%error, "ask for the current permissions");
            None
        }
    }
}

pub(super) fn fresh_grants() -> Option<Grants> {
    let asked = std::env::current_exe().and_then(|program| {
        std::process::Command::new(program)
            .arg("permissions")
            .stdin(Stdio::null())
            .output()
    });
    match asked {
        Ok(output) => asked_grants(&output),
        Err(error) => {
            tracing::warn!(%error, "ask for the current permissions");
            None
        }
    }
}

fn start(marker: MainThreadMarker) -> Result<ExitCode, ModeError> {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => work(marker, share()),
        ["rehearse"] => work(marker, show_once()),
        ["session"] => stay(),
        ["permissions"] => print_grants(),
        ["setup"] => Ok(setup::guide(marker)),
        ["review"] => Ok(setup::guide_when_incomplete(marker)),
        ["ask", name] => Ok(sharing::ask(marker, name)),
        ["sharing"] => sharing::show(marker).map_err(ModeError::Sharing),
        _ => Err(ModeError::Usage),
    }
}

pub fn run() -> ExitCode {
    let marker = MainThreadMarker::new().expect("invariant: the program starts on the main thread");
    match start(marker) {
        Ok(code) => code,
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "run the desktop helper");
            let line = format!("{}\n", diagnostics::chain(&error));
            if let Err(error) = std::io::stderr().write_all(line.as_bytes()) {
                tracing::debug!(%error, "print the desktop helper error");
            }
            ExitCode::from(2)
        }
    }
}
