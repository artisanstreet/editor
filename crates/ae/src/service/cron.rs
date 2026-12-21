use crate::sys::{self, RunError};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub(crate) enum CronError {
    #[error("read the crontab")]
    Read(#[source] RunError),
    #[error("write the crontab")]
    Write(#[source] RunError),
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

fn runs(line: &str, forge: &Path) -> bool {
    forge.to_str().is_some_and(|forge| {
        line.trim_start().starts_with("@reboot ") && line.contains(&command(forge))
    })
}

pub(super) fn without_entries(table: &str, forges: &[PathBuf]) -> Option<String> {
    let ours = |line: &str| forges.iter().any(|forge| runs(line, forge));
    table.lines().any(ours).then(|| {
        table
            .split_inclusive('\n')
            .filter(|line| !ours(line))
            .collect()
    })
}

pub(super) fn with_entry(table: &str, entry: &str, forges: &[PathBuf]) -> String {
    let mut table = without_entries(table, forges).unwrap_or_else(|| table.to_owned());
    if !table.is_empty() && !table.ends_with('\n') {
        table.push('\n');
    }
    table.push_str(entry);
    table.push('\n');
    table
}

fn table() -> Result<Option<String>, CronError> {
    match sys::output("crontab", &["-l"]) {
        Ok(table) => Ok(Some(table)),
        Err(RunError::Start { .. }) => Ok(None),
        Err(RunError::Failed { stderr, .. }) if stderr.contains("no crontab") => {
            Ok(Some(String::new()))
        }
        Err(source) => Err(CronError::Read(source)),
    }
}

fn replace(table: &str) -> Result<(), CronError> {
    sys::feed("crontab", &["-"], table).map_err(CronError::Write)
}

pub(super) fn install(entry: &str, forges: &[PathBuf]) -> Result<Installed, CronError> {
    match table()? {
        Some(table) => {
            replace(&with_entry(&table, entry, forges))?;
            Ok(Installed::Yes)
        }
        None => Ok(Installed::NoCrontab),
    }
}

pub(super) fn remove(forges: &[PathBuf]) -> Result<(), CronError> {
    match table()?.and_then(|table| without_entries(&table, forges)) {
        Some(remaining) => replace(&remaining),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "../../tests/service/cron.rs"]
mod tests;
