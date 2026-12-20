use super::protocol::Entry;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Local<'a> {
    Absent,
    Revoked,
    Present { fingerprint: &'a str, due: bool },
}

impl<'a> Local<'a> {
    const fn fingerprint(self) -> Option<&'a str> {
        match self {
            Self::Present { fingerprint, .. } => Some(fingerprint),
            Self::Absent | Self::Revoked => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Keep,
    Save(u32),
    Renew(u32),
    Revoked,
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
    observed: Local<'_>,
    removing: bool,
) -> Action {
    let local = observed.fingerprint();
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
    if entry.available {
        available(record, revision, observed)
    } else {
        withdrawn(record, revision, local)
    }
}

fn available(record: Option<&Record>, revision: u32, observed: Local<'_>) -> Action {
    match (record, observed.fingerprint()) {
        (
            Some(Record {
                revision: at,
                status: Status::Bound { fingerprint, .. },
                ..
            }),
            Some(current),
        ) if *at == revision => match observed {
            Local::Present { due: true, .. } => Action::Renew(revision),
            Local::Present { due: false, .. } if fingerprint == current => Action::Keep,
            Local::Present { due: false, .. } | Local::Absent | Local::Revoked => {
                Action::Save(revision)
            }
        },
        (
            Some(Record {
                revision: at,
                status: Status::Bound { .. },
                ..
            }),
            None,
        ) if *at == revision && observed == Local::Revoked => Action::Revoked,
        (
            Some(Record {
                status: Status::Bound { fingerprint, .. },
                ..
            }),
            Some(current),
        ) if fingerprint == current => Action::Apply(revision),
        (
            Some(Record {
                revision: at,
                status: Status::Independent { fingerprint },
                ..
            }),
            Some(current),
        ) if fingerprint == current && *at == revision => Action::Keep,
        (_, None) => Action::Apply(revision),
        (_, Some(_)) => Action::Compare(revision),
    }
}

fn withdrawn(record: Option<&Record>, revision: u32, local: Option<&str>) -> Action {
    match (record, local) {
        (
            Some(Record {
                status: Status::Bound { fingerprint, .. },
                ..
            }),
            Some(current),
        ) if fingerprint == current => Action::Clear(revision),
        (
            Some(Record {
                revision: at,
                status: Status::Removed,
                ..
            }),
            Some(_),
        ) if *at == revision => Action::Save(revision),
        (
            Some(Record {
                revision: at,
                status: Status::Removed,
                ..
            }),
            None,
        ) if *at == revision => Action::Keep,
        (_, None) => Action::Acknowledge(revision),
        (_, Some(_)) => Action::Keep,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Settlement {
    Bind,
    Adopt,
    Publish,
    Diverge,
}

pub(super) const fn settle(identical: bool, local_against_remote: Option<Ordering>) -> Settlement {
    match (identical, local_against_remote) {
        (true, _) => Settlement::Bind,
        (false, Some(Ordering::Greater)) => Settlement::Publish,
        (false, Some(Ordering::Less | Ordering::Equal)) => Settlement::Adopt,
        (false, None) => Settlement::Diverge,
    }
}

#[cfg(test)]
#[path = "../../tests/credentials/state.rs"]
mod tests;
