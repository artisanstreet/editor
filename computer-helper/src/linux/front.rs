use super::{
    Desktop,
    above::{self, Cover},
    hyprland::{self, HyprlandError},
    sway::{self, SwayError},
};
use crate::wire::Outcome;
use platform_linux::{
    security_prompt::process_name_for_pid,
    wayland::{activate_window, list_windows_checked, shell_helper, sway_ipc},
    x11::{self, WindowInfo},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_millis(800);
const SETTLE: Duration = Duration::from_millis(1000);
const POLL: Duration = Duration::from_millis(25);
const SIGN_IN_AGAIN: &str = "GNOME only lets agents use the mouse and keyboard in a window through Artisan's extension. It is installed now and starts the next time the user signs in to this computer. Ask the user to sign out and in once.";

#[derive(Debug, thiserror::Error)]
enum FrontError {
    #[error("{0}")]
    Desktop(String),
    #[error(transparent)]
    Hyprland(#[from] HyprlandError),
    #[error(transparent)]
    Sway(#[from] SwayError),
    #[error("read which windows are above window {window}")]
    Stack {
        window: u64,
        #[source]
        source: serde_json::Error,
    },
    #[error("window {window} is gone")]
    Gone { window: u64 },
    #[error("window {window} did not come to the front")]
    Stayed { window: u64 },
    #[error("{SIGN_IN_AGAIN}")]
    NeedsSignIn,
}

impl FrontError {
    fn code(&self) -> &'static str {
        match self {
            Self::NeedsSignIn => "front_needs_sign_in",
            Self::Desktop(_)
            | Self::Hyprland(_)
            | Self::Sway(_)
            | Self::Stack { .. }
            | Self::Gone { .. }
            | Self::Stayed { .. } => "foreground_unavailable",
        }
    }
}

fn desktop(error: &(impl std::fmt::Display + ?Sized)) -> FrontError {
    FrontError::Desktop(format!("{error:#}"))
}

fn listed() -> Result<Vec<WindowInfo>, FrontError> {
    list_windows_checked(None).map_err(|error| desktop(&error))
}

fn topmost(windows: &[WindowInfo], wanted: u64) -> Option<u64> {
    let top = windows
        .iter()
        .filter(|window| window.is_on_screen)
        .max_by_key(|window| window.z_index)?;
    let target = windows.iter().find(|window| window.xid == wanted);
    let own_popup =
        top.title.starts_with("Popup of ") && target.is_some_and(|target| target.pid == top.pid);
    Some(if own_popup { wanted } else { top.xid })
}

fn focused(here: Desktop, wanted: u64) -> Result<Option<u64>, FrontError> {
    let until = Instant::now() + PATIENCE;
    match here {
        Desktop::Hyprland => Ok(hyprland::active()?),
        Desktop::Sway => sway_ipc::focused(until)
            .map(|found| found.map(|(_, window)| window))
            .map_err(|error| desktop(&error)),
        Desktop::Gnome if !shell_helper::available() => Err(FrontError::NeedsSignIn),
        Desktop::Gnome => shell_helper::trusted_focus(until)
            .map(|found| found.map(|(_, window)| window))
            .map_err(|error| desktop(&error)),
        Desktop::Kde | Desktop::Other => Ok(topmost(&listed()?, wanted)),
        Desktop::X11 => Ok(x11::active_window()),
    }
}

fn raise(here: Desktop, window: u64) -> Result<(), FrontError> {
    let process = || {
        listed()?
            .into_iter()
            .find(|listed| listed.xid == window)
            .map(|listed| listed.pid)
            .ok_or(FrontError::Gone { window })
    };
    match here {
        Desktop::Hyprland => Ok(hyprland::focus(window)?),
        Desktop::Gnome => {
            let process = process()?.ok_or(FrontError::Gone { window })?;
            shell_helper::trusted_focus_window(process, window, Instant::now() + PATIENCE)
                .map_err(|error| desktop(&error))
        }
        Desktop::Kde | Desktop::Sway | Desktop::Other => {
            activate_window(window, process()?).map_err(|error| desktop(&error))
        }
        Desktop::X11 => platform_linux::input::x11_activate_window_persistent(window)
            .map(|_| ())
            .map_err(|error| desktop(&error)),
    }
}

fn covers(here: Desktop, window: u64) -> Result<Vec<Cover>, FrontError> {
    let stack = |source| FrontError::Stack { window, source };
    match here {
        Desktop::Hyprland => above::on_hyprland(&hyprland::clients()?, window).map_err(stack),
        Desktop::Sway => above::on_sway(&sway::tree()?, window).map_err(stack),
        Desktop::Gnome | Desktop::Kde | Desktop::Other | Desktop::X11 => {
            Ok(above::on_a_stack(&listed()?, window))
        }
    }
}

struct Front {
    before: Option<u64>,
    above: Vec<Cover>,
}

fn front(window: u64) -> Result<Front, FrontError> {
    let here = Desktop::here();
    Ok(Front {
        before: come_forward(here, window)?,
        above: covers(here, window)?,
    })
}

fn come_forward(here: Desktop, window: u64) -> Result<Option<u64>, FrontError> {
    let before = focused(here, window)?;
    if before == Some(window) {
        return Ok(None);
    }
    raise(here, window)?;
    let until = Instant::now() + SETTLE;
    while focused(here, window)? != Some(window) {
        if Instant::now() >= until {
            return Err(FrontError::Stayed { window });
        }
        std::thread::sleep(POLL);
    }
    Ok(before)
}

pub async fn bring(arguments: &str) -> Outcome {
    let failed = |code: &str, text: String| Outcome::Failed {
        code: Some(code.to_owned()),
        text,
        data: Value::Null,
    };
    let window = match serde_json::from_str::<Value>(arguments) {
        Ok(arguments) => arguments.get("window_id").and_then(Value::as_u64),
        Err(error) => return failed("invalid_arguments", error.to_string()),
    };
    let Some(window) = window else {
        return failed("invalid_arguments", "no window was named".to_owned());
    };
    let brought = tokio::task::spawn_blocking(move || front(window))
        .await
        .expect("invariant: bringing a window to the front does not panic");
    match brought {
        Ok(Front { before, above }) => Outcome::Done {
            data: json!({
                "previous_fg_hwnd": before.map(|before| format!("{before:#x}")),
                "above": above,
            }),
            picture: None,
        },
        Err(error) => failed(error.code(), crate::chain(&error)),
    }
}

pub fn programs(outcome: Outcome) -> Outcome {
    match outcome {
        Outcome::Done { mut data, picture } => {
            for window in data
                .get_mut("windows")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                let program = window
                    .get("pid")
                    .and_then(Value::as_u64)
                    .and_then(|process| u32::try_from(process).ok())
                    .and_then(process_name_for_pid);
                if let Some(program) = program {
                    window["program"] = Value::String(program);
                }
            }
            Outcome::Done { data, picture }
        }
        failed @ Outcome::Failed { .. } => failed,
    }
}
