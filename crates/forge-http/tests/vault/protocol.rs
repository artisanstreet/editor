use super::*;

fn machine(account_id: &str, machine_id: &str, byte: u8) -> Identity {
    Identity::machine(account_id, machine_id, &[byte; 32]).unwrap()
}

fn device(machine_id: &str, user: &Identity) -> Device {
    Device {
        machine_id: machine_id.to_owned(),
        enabled: true,
        profile: user.profile.clone(),
    }
}

fn single(user: &Identity) -> Vault {
    Vault {
        id: "editor-a".to_owned(),
        owner: None,
        recovery: None,
        devices: vec![device("studio", user)],
        entries: vec![],
    }
}

fn key() -> Credential {
    Credential::Openai {
        secret: "test-credential".into(),
    }
}

#[test]
fn the_passwords_device_vector_is_scoped_to_account_and_computer() {
    let studio = machine("account-A", "machine-A", 7);
    assert_eq!(
        studio.profile.id,
        "_5rIWsi6lSynKEPYJ7ig1msBVP4SutNKqUWKHF0TPU0"
    );
    assert_ne!(
        studio.profile.id,
        machine("account-B", "machine-A", 7).profile.id
    );
    assert_ne!(
        studio.profile.id,
        machine("account-A", "machine-B", 7).profile.id
    );
}

#[test]
fn enrollment_passwords_activation_and_revocation_require_new_grants() {
    let studio = machine("a", "studio", 3);
    let mini = machine("a", "mini", 5);
    let passwords = Identity::from_seed(&[8; 32]).unwrap();
    let mut vault = single(&studio);
    let engine = EngineId::Codex;
    let first = vault
        .revise(&studio, engine, Action::Save, Some(&key()))
        .unwrap();
    let wire = serde_json::to_string(&first).unwrap();
    assert!(!wire.contains(key().secret().expose()));
    let packet = serde_json::from_str::<Packet>(&wire).unwrap();
    vault.entries.push(packet);
    vault.devices.push(device("mini", &mini));
    vault.owner = Some(passwords.profile.clone());
    vault.verify(&mini, "mini").unwrap();
    assert!(matches!(
        vault.entries[0].open(&mini).unwrap(),
        Entry::Waiting
    ));
    assert!(matches!(
        vault.entries[0].open(&passwords).unwrap(),
        Entry::Waiting
    ));
    assert!(!vault.entries[0].addressed(&vault.recipients().unwrap()));
    let Entry::Ready(credential) = vault.entries[0].open(&studio).unwrap() else {
        panic!("the writer must have a grant")
    };
    let granted = vault
        .revise(&studio, engine, Action::Grant, Some(&credential))
        .unwrap();
    assert_ne!(first.ciphertext, granted.ciphertext);
    assert!(granted.addressed(&vault.recipients().unwrap()));
    for recipient in [&studio, &mini, &passwords] {
        assert!(matches!(granted.open(recipient).unwrap(), Entry::Ready(value) if value == key()));
    }
    vault.entries[0] = granted;
    vault.devices[1].enabled = false;
    assert!(matches!(
        vault.verify(&mini, "mini"),
        Err(PacketError::Identity)
    ));
    let rotated = vault
        .revise(&passwords, engine, Action::Grant, Some(&key()))
        .unwrap();
    assert!(matches!(rotated.open(&mini).unwrap(), Entry::Waiting));
    assert!(matches!(rotated.open(&studio).unwrap(), Entry::Ready(value) if value == key()));
    vault.entries[0] = rotated;
    let deleted = vault.revise(&studio, engine, Action::Remove, None).unwrap();
    assert!(matches!(deleted.open(&passwords).unwrap(), Entry::Removed));
    assert!(deleted.keys.is_empty());
    vault.entries[0] = deleted;
    assert!(matches!(
        vault.revise(&studio, engine, Action::Grant, Some(&key())),
        Err(PacketError::Revision)
    ));
}

#[test]
fn a_signed_snapshot_cannot_bring_back_a_removed_key_or_fork_an_observed_revision() {
    let studio = machine("a", "studio", 3);
    let engine = EngineId::Codex;
    let saved = |user: &Identity| {
        let mut vault = single(user);
        vault.entries.push(
            vault
                .revise(user, engine, Action::Save, Some(&key()))
                .unwrap(),
        );
        vault
    };
    let initial = saved(&studio);
    let mut latest = saved(&studio);
    latest.verify(&studio, "studio").unwrap();
    assert!(matches!(
        latest.verify_progress(&initial),
        Err(PacketError::Rollback)
    ));
    latest.entries[0] = initial
        .revise(&studio, engine, Action::Remove, None)
        .unwrap();
    latest.verify_progress(&initial).unwrap();
    latest.verify_progress(&latest).unwrap();
    assert!(matches!(
        initial.verify_progress(&latest),
        Err(PacketError::Rollback)
    ));
    assert!(matches!(
        single(&studio).verify_progress(&latest),
        Err(PacketError::Rollback)
    ));
}

#[test]
fn signatures_and_authenticated_encryption_bind_the_slot_and_revision() {
    let studio = machine("a", "studio", 3);
    let mut vault = single(&studio);
    let packet = vault
        .revise(&studio, EngineId::Codex, Action::Save, Some(&key()))
        .unwrap();
    assert!(packet.verify("other-vault").is_err());
    let mut altered = packet.clone();
    altered.ciphertext.as_mut().unwrap().push('1');
    assert!(altered.verify(&vault.id).is_err());
    let mut replayed = packet.clone();
    replayed.engine = EngineId::Claude;
    assert!(replayed.verify(&vault.id).is_err());
    replayed.signature = studio
        .sign("editor-revision", &replayed.message().unwrap())
        .unwrap();
    replayed.verify(&vault.id).unwrap();
    assert!(matches!(
        replayed.open(&studio),
        Err(PacketError::Crypto(CryptoError::Cipher(_)))
    ));
    let mut newer = packet.clone();
    newer.revision += 1;
    assert!(matches!(
        newer.open(&studio),
        Err(PacketError::Crypto(CryptoError::Cipher(_)))
    ));
    vault.entries.extend([packet.clone(), packet]);
    assert!(matches!(
        vault.verify(&studio, "studio"),
        Err(PacketError::Revision)
    ));
}
