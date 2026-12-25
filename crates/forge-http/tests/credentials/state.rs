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

const fn present(fingerprint: &str) -> Local<'_> {
    Local::Present {
        fingerprint,
        due: false,
    }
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
        plan("alice", None, None, present("saved"), false),
        Action::Save(0)
    );
    assert_eq!(
        plan("alice", None, Some(&cloud), Local::Absent, false),
        Action::Apply(3)
    );
    assert_eq!(
        plan("alice", None, Some(&cloud), present("mine"), false),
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
            present("mine"),
            false
        ),
        Action::Keep
    );
    assert_eq!(
        plan(
            "alice",
            Some(&independent),
            Some(&entry(4, false)),
            present("mine"),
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
        plan(
            "bob",
            Some(&previous),
            Some(&remote),
            present("saved"),
            false
        ),
        Action::Detach
    );
    assert_eq!(
        plan("bob", Some(&previous), None, present("different"), false),
        Action::Keep
    );
    assert_eq!(
        plan("bob", Some(&original), None, present("saved"), false),
        Action::Keep
    );
    assert_eq!(
        plan("bob", Some(&original), None, Local::Absent, false),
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
    assert_eq!(decide(3, true, present("saved")), Action::Keep);
    assert_eq!(decide(3, true, present("rotated")), Action::Save(3));
    assert_eq!(decide(4, true, present("saved")), Action::Apply(4));
    assert_eq!(decide(4, true, present("different")), Action::Compare(4));
    assert_eq!(decide(4, false, present("saved")), Action::Clear(4));
    assert_eq!(decide(4, false, present("different")), Action::Keep);
    assert_eq!(decide(2, true, Local::Absent), Action::Stale);
    assert_eq!(
        plan("alice", Some(&snapshot), None, present("saved"), false),
        Action::Stale
    );
}

#[test]
fn an_explicit_logout_is_distinct_from_a_missing_cache_and_reauthentication_can_follow_it() {
    let cloud = entry(3, true);
    let saved = link(Origin::Local);
    assert_eq!(
        plan("alice", Some(&saved), Some(&cloud), Local::Absent, false),
        Action::Apply(3)
    );
    assert_eq!(
        plan("alice", Some(&saved), Some(&cloud), present("saved"), true),
        Action::Keep
    );
    assert_eq!(
        plan("alice", Some(&saved), Some(&cloud), present("new"), true),
        Action::Save(3)
    );
    assert_eq!(
        plan("alice", Some(&saved), Some(&cloud), Local::Absent, true),
        Action::Remove(3)
    );
    assert_eq!(
        plan(
            "alice",
            Some(&saved),
            Some(&entry(4, false)),
            Local::Absent,
            true
        ),
        Action::Acknowledge(4)
    );
    let removed = record(Status::Removed);
    let empty = entry(3, false);
    assert_eq!(
        plan("alice", Some(&removed), Some(&empty), Local::Absent, false),
        Action::Keep
    );
    assert_eq!(
        plan("alice", Some(&removed), Some(&empty), present("new"), false),
        Action::Save(3)
    );
}

#[test]
fn a_login_the_provider_revoked_is_replaced_unless_the_synced_copy_is_the_revoked_one() {
    let shared = link(Origin::Local);
    let independent = record(Status::Independent {
        fingerprint: "mine".to_owned(),
    });
    assert_eq!(
        plan(
            "alice",
            Some(&shared),
            Some(&entry(3, true)),
            Local::Revoked,
            false
        ),
        Action::Revoked
    );
    assert_eq!(
        plan(
            "alice",
            Some(&shared),
            Some(&entry(4, true)),
            Local::Revoked,
            false
        ),
        Action::Apply(4)
    );
    assert_eq!(
        plan(
            "alice",
            Some(&independent),
            Some(&entry(3, true)),
            Local::Revoked,
            false
        ),
        Action::Apply(3)
    );
    assert_eq!(
        plan("alice", None, Some(&entry(3, true)), Local::Revoked, false),
        Action::Apply(3)
    );
    assert_eq!(
        plan("alice", None, None, Local::Revoked, false),
        Action::Keep
    );
}

#[test]
fn only_a_shared_login_that_is_current_and_due_is_renewed() {
    let due = Local::Present {
        fingerprint: "saved",
        due: true,
    };
    let rotated = Local::Present {
        fingerprint: "rotated",
        due: true,
    };
    let shared = link(Origin::Restored);
    let independent = record(Status::Independent {
        fingerprint: "saved".to_owned(),
    });
    assert_eq!(
        plan("alice", Some(&shared), Some(&entry(3, true)), due, false),
        Action::Renew(3)
    );
    assert_eq!(
        plan(
            "alice",
            Some(&shared),
            Some(&entry(3, true)),
            rotated,
            false
        ),
        Action::Renew(3)
    );
    assert_eq!(
        plan("alice", Some(&shared), Some(&entry(4, true)), due, false),
        Action::Apply(4)
    );
    assert_eq!(
        plan(
            "alice",
            Some(&independent),
            Some(&entry(3, true)),
            due,
            false
        ),
        Action::Keep
    );
    assert_eq!(plan("alice", None, None, due, false), Action::Save(0));
}

#[test]
fn forked_copies_of_one_account_settle_on_the_newest_login() {
    use std::cmp::Ordering;
    assert_eq!(settle(true, None), Settlement::Bind);
    assert_eq!(settle(false, Some(Ordering::Greater)), Settlement::Publish);
    assert_eq!(settle(false, Some(Ordering::Less)), Settlement::Adopt);
    assert_eq!(settle(false, Some(Ordering::Equal)), Settlement::Adopt);
    assert_eq!(settle(false, None), Settlement::Diverge);
}
