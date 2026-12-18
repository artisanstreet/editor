#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Base<'a> {
    Unknown,
    Applied { revision: u32, fingerprint: &'a str },
    Removed { revision: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change<'a> {
    Set { revision: u32, fingerprint: &'a str },
    Removed { revision: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Keep,
    Settle { revision: u32 },
    Apply { revision: u32 },
    Delete { revision: u32 },
    Acknowledge { revision: u32 },
    Push { previous: u32 },
    Remove { previous: u32 },
}

pub(super) fn plan(base: Base<'_>, change: Option<Change<'_>>, local: Option<&str>) -> Step {
    match (change, base, local) {
        (
            Some(Change::Set {
                revision,
                fingerprint,
            }),
            _,
            Some(local),
        ) if fingerprint == local => Step::Settle { revision },
        (Some(Change::Set { revision, .. }), Base::Applied { fingerprint, .. }, Some(local))
            if fingerprint != local =>
        {
            Step::Push { previous: revision }
        }
        (Some(Change::Set { revision, .. }), _, _) => Step::Apply { revision },
        (Some(Change::Removed { revision }), _, None) => Step::Acknowledge { revision },
        (Some(Change::Removed { revision }), Base::Applied { fingerprint, .. }, Some(local))
            if fingerprint == local =>
        {
            Step::Delete { revision }
        }
        (Some(Change::Removed { revision }), _, Some(_)) => Step::Push { previous: revision },
        (None, Base::Applied { fingerprint, .. }, Some(local)) if fingerprint == local => {
            Step::Keep
        }
        (None, Base::Applied { revision, .. } | Base::Removed { revision }, Some(_)) => {
            Step::Push { previous: revision }
        }
        (None, Base::Applied { revision, .. }, None) => Step::Remove { previous: revision },
        (None, Base::Unknown, Some(_)) => Step::Push { previous: 0 },
        (None, Base::Unknown | Base::Removed { .. }, None) => Step::Keep,
    }
}

#[cfg(test)]
#[path = "../../tests/settings/plan.rs"]
mod tests;
