use super::protocol::Entry;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Origin {
    Local,
    Restored,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Status {
    Bound { fingerprint: String, origin: Origin },
    Independent { fingerprint: String },
    Removed,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Record {
    pub account: String,
    pub revision: u32,
    pub status: Status,
}

impl Record {
    pub(super) fn restored(&self, local: Option<&str>) -> bool {
        matches!(&self.status, Status::Bound { fingerprint, origin: Origin::Restored }
            if local == Some(fingerprint.as_str()))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Keep,
    Save(u32),
    Remove(u32),
    Apply(u32),
    Compare(u32),
    Clear(u32),
    Acknowledge(u32),
    Detach,
    Stale,
}

pub(super) fn plan(
    account: &str,
    record: Option<&Record>,
    remote: Option<&Entry>,
    local: Option<&str>,
    removing: bool,
) -> Action {
    if let Some(previous) = record
        && previous.account != account
    {
        return if previous.restored(local) || local.is_none() {
            Action::Detach
        } else {
            Action::Keep
        };
    }
    let Some(entry) = remote else {
        return match (record, local, removing) {
            (Some(_), _, _) => Action::Stale,
            (None, Some(_), false) => Action::Save(0),
            (None, _, _) => Action::Keep,
        };
    };
    let revision = entry.revision;
    if let Some(previous) = record
        && previous.revision > revision
    {
        return Action::Stale;
    }
    if removing
        && local.is_none()
        && let Some(previous) = record
        && matches!(previous.status, Status::Bound { .. })
        && entry.available
        && previous.revision == revision
    {
        return Action::Remove(revision);
    }
    match (record, local, entry.available) {
        (
            Some(Record {
                revision: at,
                status: Status::Bound { fingerprint, .. },
                ..
            }),
            Some(current),
            true,
        ) if *at == revision => {
            if fingerprint == current {
                Action::Keep
            } else {
                Action::Save(revision)
            }
        }
        (
            Some(Record {
                status: Status::Bound { fingerprint, .. },
                ..
            }),
            Some(current),
            true,
        ) if fingerprint == current => Action::Apply(revision),
        (
            Some(Record {
                revision: at,
                status: Status::Independent { fingerprint },
                ..
            }),
            Some(current),
            true,
        ) if fingerprint == current && *at == revision => Action::Keep,
        (_, None, true) => Action::Apply(revision),
        (_, Some(_), true) => Action::Compare(revision),
        (
            Some(Record {
                status: Status::Bound { fingerprint, .. },
                ..
            }),
            Some(current),
            false,
        ) if fingerprint == current => Action::Clear(revision),
        (
            Some(Record {
                revision: at,
                status: Status::Removed,
                ..
            }),
            Some(_),
            false,
        ) if *at == revision => Action::Save(revision),
        (
            Some(Record {
                revision: at,
                status: Status::Removed,
                ..
            }),
            None,
            false,
        ) if *at == revision => Action::Keep,
        (_, None, false) => Action::Acknowledge(revision),
        (_, Some(_), false) => Action::Keep,
    }
}

#[cfg(test)]
#[path = "../../tests/credentials/state.rs"]
mod tests;
