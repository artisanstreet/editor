use serde::Deserialize;
use std::{
    io::{self, Read as _, Write as _},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

const PATIENCE: Duration = Duration::from_millis(800);
const LIMIT: u64 = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum HyprlandError {
    #[error("find Hyprland's socket")]
    Nowhere,
    #[error("talk to Hyprland at {path}")]
    Talk {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("read Hyprland's windows")]
    Read(#[source] serde_json::Error),
    #[error("Hyprland refused to focus {window:#x}: {answer}")]
    Refused { window: u64, answer: String },
}

#[derive(Debug, Deserialize)]
struct Active {
    address: Option<String>,
}

fn socket() -> Result<PathBuf, HyprlandError> {
    let variable = |name| std::env::var_os(name).ok_or(HyprlandError::Nowhere);
    Ok(PathBuf::from(variable("XDG_RUNTIME_DIR")?)
        .join("hypr")
        .join(variable("HYPRLAND_INSTANCE_SIGNATURE")?)
        .join(".socket.sock"))
}

fn ask(request: &str) -> Result<Vec<u8>, HyprlandError> {
    let path = socket()?;
    let exchange = || {
        let mut stream = UnixStream::connect(&path)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        stream.write_all(request.as_bytes())?;
        let mut answer = Vec::new();
        stream.take(LIMIT).read_to_end(&mut answer)?;
        Ok(answer)
    };
    exchange().map_err(|source| HyprlandError::Talk {
        path: path.clone(),
        source,
    })
}

pub(super) fn address(answer: &[u8]) -> Result<Option<u64>, serde_json::Error> {
    let active: Active = serde_json::from_slice(answer)?;
    Ok(active
        .address
        .as_deref()
        .and_then(|address| address.strip_prefix("0x"))
        .and_then(|digits| u64::from_str_radix(digits, 16).ok())
        .filter(|address| *address != 0))
}

pub(super) fn active() -> Result<Option<u64>, HyprlandError> {
    address(&ask("j/activewindow")?).map_err(HyprlandError::Read)
}

pub(super) fn clients() -> Result<Vec<u8>, HyprlandError> {
    ask("j/clients")
}

pub(super) fn focus(window: u64) -> Result<(), HyprlandError> {
    order(
        window,
        [
            format!("dispatch hl.dsp.focus({{window=\"address:{window:#x}\"}})"),
            format!("dispatch focuswindow address:{window:#x}"),
        ],
    )?;
    order(
        window,
        [
            format!(
                "dispatch hl.dsp.window.alter_zorder({{mode=\"top\",window=\"address:{window:#x}\"}})"
            ),
            format!("dispatch alterzorder top,address:{window:#x}"),
        ],
    )
}

fn order(window: u64, ways: [String; 2]) -> Result<(), HyprlandError> {
    let mut answer = String::new();
    for request in ways {
        answer.clear();
        answer.push_str(String::from_utf8_lossy(&ask(&request)?).trim());
        if answer == "ok" {
            return Ok(());
        }
    }
    Err(HyprlandError::Refused { window, answer })
}
