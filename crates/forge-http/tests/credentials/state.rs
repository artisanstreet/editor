use super::*;
use artisan_api::EngineId;
use forge_engines::credentials::Slot;

fn record(status: Status) -> Record {
    Record {
        account: "alice".to_owned(),
        revision: 3,
        status,
    }
}

fn link(origin: Origin) -> Record {
    record(Status::Bound {
        origin,
        fingerprint: "saved".to_owned(),
    })
}

fn entry(revision: u32, available: bool) -> Entry {
    Entry {
        slot: Slot::primary(EngineId::Codex),
        revision,
        available,
    }
}

#[test]
fn new_install_restores_without_a_peer_but_keeps_an_independent_local_login() {
    let cloud = entry(3, true);
    assert_eq!(
        plan("alice", None, None, Some("saved"), false),
        Action::Save(0)
    );
    assert_eq!(
        plan("alice", None, Some(&cloud), None, false),
        Action::Apply(3)
    );
    assert_eq!(
        plan("alice", None, Some(&cloud), Some("mine"), false),
        Action::Compare(3)
    );
    let independent = record(Status::Independent {
        fingerprint: "mine".to_owned(),
    });
    assert_eq!(
        plan(
            "alice",
            Some(&independent),
            Some(&cloud),
            Some("mine"),
            false
        ),
        Action::Keep
    );
    assert_eq!(
        plan(
            "alice",
            Some(&independent),
            Some(&entry(4, false)),
            Some("mine"),
            false
        ),
        Action::Keep
    );
}

#[test]
fn switching_accounts_drops_imports_without_transferring_an_existing_local_login() {
    let remote = entry(5, true);
    let previous = link(Origin::Restored);
    let original = link(Origin::Local);
    assert_eq!(
        plan("bob", Some(&previous), Some(&remote), Some("saved"), false),
        Action::Detach
    );
    assert_eq!(
        plan("bob", Some(&previous), None, Some("different"), false),
        Action::Keep
    );
    assert_eq!(
        plan("bob", Some(&original), None, Some("saved"), false),
        Action::Keep
    );
    assert_eq!(
        plan("bob", Some(&original), None, None, false),
        Action::Detach
    );
}

#[test]
fn normal_token_rotation_converges_and_a_stale_device_cannot_resurrect_a_removed_login() {
    let snapshot = link(Origin::Restored);
    let decide = |revision, available, local| {
        plan(
            "alice",
            Some(&snapshot),
            Some(&entry(revision, available)),
            local,
            false,
        )
    };
    assert_eq!(decide(3, true, Some("saved")), Action::Keep);
    assert_eq!(decide(3, true, Some("rotated")), Action::Save(3));
    assert_eq!(decide(4, true, Some("saved")), Action::Apply(4));
    assert_eq!(decide(4, true, Some("different")), Action::Compare(4));
    assert_eq!(decide(4, false, Some("saved")), Action::Clear(4));
    assert_eq!(decide(4, false, Some("different")), Action::Keep);
    assert_eq!(decide(2, true, None), Action::Stale);
    assert_eq!(
        plan("alice", Some(&snapshot), None, Some("saved"), false),
        Action::Stale
    );
}

#[test]
fn an_explicit_logout_is_distinct_from_a_missing_cache_and_reauthentication_can_follow_it() {
    let cloud = entry(3, true);
    let saved = link(Origin::Local);
    assert_eq!(
        plan("alice", Some(&saved), Some(&cloud), None, false),
        Action::Apply(3)
    );
    assert_eq!(
        plan("alice", Some(&saved), Some(&cloud), Some("saved"), true),
        Action::Keep
    );
    assert_eq!(
        plan("alice", Some(&saved), Some(&cloud), Some("new"), true),
        Action::Save(3)
    );
    assert_eq!(
        plan("alice", Some(&saved), Some(&cloud), None, true),
        Action::Remove(3)
    );
    assert_eq!(
        plan("alice", Some(&saved), Some(&entry(4, false)), None, true),
        Action::Acknowledge(4)
    );
    let removed = record(Status::Removed);
    let empty = entry(3, false);
    assert_eq!(
        plan("alice", Some(&removed), Some(&empty), None, false),
        Action::Keep
    );
    assert_eq!(
        plan("alice", Some(&removed), Some(&empty), Some("new"), false),
        Action::Save(3)
    );
}
