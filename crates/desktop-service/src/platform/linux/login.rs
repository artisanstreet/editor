use crate::ipc::SessionId;
use std::{collections::BTreeMap, path::PathBuf};

pub(super) const CONSOLE: &str = "console";
const ACTIVE_SEAT: &str = "/run/systemd/seats/seat0";

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("session {session} has no usable {field}")]
    Field {
        session: SessionId,
        field: &'static str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Graphics {
    X11,
    Wayland,
    Unstated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) user: u32,
    pub(super) graphics: Graphics,
}

fn fields(text: &str) -> BTreeMap<&str, &str> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .collect()
}

pub(super) fn active(seat: &str) -> SessionId {
    let session = fields(seat).get("ACTIVE").copied().unwrap_or(CONSOLE);
    SessionId::new(session)
}

pub(super) fn entry(session: &SessionId, text: &str) -> Result<Entry, LoginError> {
    let fields = fields(text);
    let user = fields
        .get("UID")
        .and_then(|user| user.parse().ok())
        .ok_or_else(|| LoginError::Field {
            session: session.clone(),
            field: "UID",
        })?;
    let graphics = match fields.get("TYPE").copied() {
        Some("x11") => Graphics::X11,
        Some("wayland") => Graphics::Wayland,
        Some(_) | None => Graphics::Unstated,
    };
    Ok(Entry { user, graphics })
}

fn read(path: PathBuf) -> Result<String, LoginError> {
    std::fs::read_to_string(&path).map_err(|source| LoginError::Read { path, source })
}

pub(super) fn showing() -> Result<SessionId, LoginError> {
    Ok(active(&read(PathBuf::from(ACTIVE_SEAT))?))
}

pub(super) fn look_up(session: &SessionId) -> Result<Entry, LoginError> {
    let text = read(PathBuf::from("/run/systemd/sessions").join(session.as_str()))?;
    entry(session, &text)
}

pub(super) fn session_in(groups: &str) -> Option<SessionId> {
    groups
        .split(['/', '\n'])
        .filter_map(|part| part.strip_prefix("session-")?.strip_suffix(".scope"))
        .next_back()
        .map(SessionId::new)
}

pub(super) fn session_of(process: u32) -> Option<SessionId> {
    match std::fs::read_to_string(format!("/proc/{process}/cgroup")) {
        Ok(groups) => session_in(&groups),
        Err(error) => {
            tracing::debug!(process, %error, "the session of a process is unknown");
            None
        }
    }
}
