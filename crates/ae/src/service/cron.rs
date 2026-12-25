use crate::sys::{self, RemoveError, RunError, WriteError};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub(crate) enum CronError {
    #[error("read the crontab")]
    Read(#[source] RunError),
    #[error("write the crontab")]
    Write(#[source] RunError),
    #[error("the crontab is not UTF-8, so it can't be safely updated")]
    Encoding(#[source] std::string::FromUtf8Error),
    #[error("read ae's scheduled job from {}", path.display())]
    ReadRecord {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid scheduled Forge job in {}", path.display())]
    InvalidRecord { path: PathBuf },
    #[error("record the scheduled Forge job")]
    Record(#[source] WriteError),
    #[error("clear the scheduled Forge job record")]
    Clear(#[source] RemoveError),
    #[error(
        "the crontab update failed ({write}) and the previous job record could not be restored"
    )]
    Restore {
        write: Box<RunError>,
        #[source]
        source: Box<Self>,
    },
    #[error("crontab is unavailable to remove the job recorded in {}", path.display())]
    Unavailable { path: PathBuf },
    #[error("a crontab line can't hold {}", path.display())]
    Unrepresentable { path: PathBuf },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Installed {
    Yes,
    NoCrontab,
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''")).replace('%', r"\%")
}

fn representable(path: &Path) -> Result<&str, CronError> {
    path.to_str()
        .filter(|text| !text.contains(['\n', '\r']))
        .ok_or_else(|| CronError::Unrepresentable {
            path: path.to_owned(),
        })
}

fn command(forge: &str) -> String {
    format!("{} --log ", quoted(forge))
}

pub(super) fn entry(
    forge: &Path,
    log: &Path,
    environment: &[(&str, PathBuf)],
) -> Result<String, CronError> {
    let mut line = "@reboot ".to_owned();
    for (name, value) in environment {
        line.push_str(name);
        line.push('=');
        line.push_str(&quoted(representable(value)?));
        line.push(' ');
    }
    line.push_str(&command(representable(forge)?));
    line.push_str(&quoted(representable(log)?));
    Ok(line)
}

fn without_entry(table: &str, previous: &str) -> Option<String> {
    let mut remaining = String::with_capacity(table.len());
    let mut removed = false;
    for line in table.split_inclusive('\n') {
        if !removed && line.trim_end_matches(['\n', '\r']) == previous {
            removed = true;
        } else {
            remaining.push_str(line);
        }
    }
    removed.then_some(remaining)
}

fn with_entry(table: &str, entry: &str, previous: Option<&str>) -> String {
    let mut table = previous
        .and_then(|line| without_entry(table, line))
        .unwrap_or_else(|| table.to_owned());
    if !table.is_empty() && !table.ends_with('\n') {
        table.push('\n');
    }
    table.push_str(entry);
    table.push('\n');
    table
}

fn table() -> Result<Option<String>, CronError> {
    match sys::output_bytes("crontab", &["-l"], &[("LC_ALL", "C")]) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(CronError::Encoding),
        Err(RunError::Start { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            Ok(None)
        }
        Err(RunError::Failed { status, stderr, .. })
            if status.code() == Some(1)
                && stderr.strip_prefix("no crontab for ").is_some_and(|user| {
                    !user.is_empty() && !user.contains(char::is_whitespace)
                }) =>
        {
            Ok(Some(String::new()))
        }
        Err(source) => Err(CronError::Read(source)),
    }
}

fn recorded(record: &Path) -> Result<Option<String>, CronError> {
    match std::fs::read_to_string(record) {
        Ok(entry)
            if entry.starts_with("@reboot ")
                && !entry.contains(['\r', '\n'])
                && entry.contains("' --log '") =>
        {
            Ok(Some(entry))
        }
        Ok(_) => Err(CronError::InvalidRecord {
            path: record.to_owned(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(CronError::ReadRecord {
            path: record.to_owned(),
            source,
        }),
    }
}

fn remember(record: &Path, entry: Option<&str>) -> Result<(), CronError> {
    match entry {
        Some(line) => sys::write(record, line).map_err(CronError::Record),
        None => sys::remove(record).map_err(CronError::Clear),
    }
}

pub(super) fn install(entry: &str, record: &Path) -> Result<Installed, CronError> {
    let Some(table) = table()? else {
        return Ok(Installed::NoCrontab);
    };
    let previous = recorded(record)?;
    if table.lines().any(|line| line == entry) {
        if let Some(old) = previous.as_deref().filter(|old| *old != entry) {
            clear(record, &table, old)?;
        }
        return Ok(Installed::Yes);
    }
    let updated = with_entry(&table, entry, previous.as_deref());
    remember(record, Some(entry))?;
    if let Err(write) = sys::feed("crontab", &["-"], &updated) {
        return Err(match remember(record, previous.as_deref()) {
            Ok(()) => CronError::Write(write),
            Err(source) => CronError::Restore {
                write: Box::new(write),
                source: Box::new(source),
            },
        });
    }
    Ok(Installed::Yes)
}

fn clear(record: &Path, table: &str, previous: &str) -> Result<(), CronError> {
    if let Some(remaining) = without_entry(table, previous) {
        sys::feed("crontab", &["-"], &remaining).map_err(CronError::Write)?;
    }
    remember(record, None)
}

pub(super) fn remove(record: &Path) -> Result<(), CronError> {
    if let Some(previous) = recorded(record)? {
        let table = table()?.ok_or_else(|| CronError::Unavailable {
            path: record.to_owned(),
        })?;
        clear(record, &table, &previous)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/service/cron.rs"]
mod tests;
