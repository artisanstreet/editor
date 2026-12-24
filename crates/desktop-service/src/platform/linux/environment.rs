use super::login::{Graphics, session_in};
use crate::ipc::SessionId;
use std::{collections::BTreeMap, ffi::OsStr, os::unix::fs::FileTypeExt as _, path::Path};

const SHARED: [&str; 20] = [
    "DBUS_SESSION_BUS_ADDRESS",
    "DESKTOP_SESSION",
    "DISPLAY",
    "GDMSESSION",
    "HOME",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "LANG",
    "LOGNAME",
    "SWAYSOCK",
    "USER",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_CURRENT_DESKTOP",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_DESKTOP",
    "XDG_SESSION_ID",
    "XDG_SESSION_TYPE",
    "XDG_STATE_HOME",
    "XKB_DEFAULT_LAYOUT",
];

pub(super) type Variables = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kinship {
    UserManager,
    Session,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Process {
    pub(super) user: u32,
    pub(super) group: u32,
    pub(super) groups: String,
    pub(super) environment: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Surroundings {
    pub(super) group: Option<u32>,
    pub(super) variables: Variables,
}

fn variables(environment: &[u8]) -> Variables {
    environment
        .split(|byte| *byte == 0)
        .filter_map(|entry| std::str::from_utf8(entry).ok()?.split_once('='))
        .filter(|(name, value)| SHARED.contains(name) && !value.is_empty())
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

fn kinship(process: &Process, variables: &Variables, session: &SessionId) -> Option<Kinship> {
    if let Some(own) = session_in(&process.groups) {
        return (own == *session).then_some(Kinship::Session);
    }
    match variables.get("XDG_SESSION_ID") {
        Some(own) if own == session.as_str() => Some(Kinship::Session),
        Some(_) => None,
        None => Some(Kinship::UserManager),
    }
}

pub(super) fn surroundings(
    processes: impl IntoIterator<Item = Process>,
    user: u32,
    session: &SessionId,
    graphics: Graphics,
) -> Surroundings {
    let mut kin: Vec<_> = processes
        .into_iter()
        .filter(|process| process.user == user)
        .filter_map(|process| {
            let variables = variables(&process.environment);
            let kinship = kinship(&process, &variables, session)?;
            let shown = match graphics {
                Graphics::X11 => variables.contains_key("DISPLAY"),
                Graphics::Wayland => variables.contains_key("WAYLAND_DISPLAY"),
                Graphics::Unstated => {
                    variables.contains_key("WAYLAND_DISPLAY") || variables.contains_key("DISPLAY")
                }
            };
            Some(((shown, kinship, variables.len()), process.group, variables))
        })
        .collect();
    kin.sort_by_key(|(rank, _, _)| std::cmp::Reverse(*rank));
    let group = kin.first().map(|(_, group, _)| *group);
    let mut merged = Variables::new();
    for (_, _, variables) in kin {
        for (name, value) in variables {
            merged.entry(name).or_insert(value);
        }
    }
    if graphics == Graphics::X11 {
        merged.remove("WAYLAND_DISPLAY");
    }
    Surroundings {
        group,
        variables: merged,
    }
}

fn number(status: &str, field: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn process(directory: &Path) -> Result<Option<Process>, std::io::Error> {
    let status = std::fs::read_to_string(directory.join("status"))?;
    let (Some(user), Some(group)) = (number(&status, "Uid"), number(&status, "Gid")) else {
        return Ok(None);
    };
    Ok(Some(Process {
        user,
        group,
        groups: std::fs::read_to_string(directory.join("cgroup"))?,
        environment: std::fs::read(directory.join("environ"))?,
    }))
}

fn numbered(name: &OsStr) -> bool {
    name.as_encoded_bytes().iter().all(u8::is_ascii_digit)
}

pub(super) fn processes() -> Result<Vec<Process>, std::io::Error> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        if !numbered(&entry.file_name()) {
            continue;
        }
        match process(&entry.path()) {
            Ok(process) => found.extend(process),
            Err(error) => {
                tracing::trace!(path = ?entry.path(), %error, "a process ended or is private");
            }
        }
    }
    Ok(found)
}

fn names(directory: &Path, user: u32) -> Result<Vec<String>, std::io::Error> {
    let status = std::fs::read_to_string(directory.join("status"))?;
    if number(&status, "Uid") != Some(user) {
        return Ok(Vec::new());
    }
    let started = std::fs::read_to_string(directory.join("comm"))?;
    let mut names = vec![started.trim_end().to_owned()];
    match std::fs::read_link(directory.join("exe")) {
        Ok(program) => names.extend(
            program
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
        ),
        Err(error) => {
            tracing::trace!(path = ?directory, %error, "a process ended or has no program file");
        }
    }
    Ok(names)
}

pub(super) fn programs(user: u32) -> Result<Vec<String>, std::io::Error> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        if !numbered(&entry.file_name()) {
            continue;
        }
        match names(&entry.path(), user) {
            Ok(names) => found.extend(names),
            Err(error) => {
                tracing::trace!(path = ?entry.path(), %error, "a process ended");
            }
        }
    }
    Ok(found)
}

fn sockets(directory: &Path) -> Result<Vec<String>, std::io::Error> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("wayland-") && entry.file_type()?.is_socket() {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

pub(super) fn wayland_socket(user: u32) -> Option<String> {
    match sockets(Path::new(&format!("/run/user/{user}"))) {
        Ok(names) => names.into_iter().next(),
        Err(error) => {
            tracing::debug!(user, %error, "the account has no readable runtime directory");
            None
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/platform/linux/environment.rs"]
mod tests;
