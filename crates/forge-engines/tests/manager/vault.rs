use super::{
    Engines, InactiveVault,
    context_tests::{codex_manager, codex_until},
};
use crate::vault::Credential;
use artisan_api::{EngineId, InstallState, SignInState, VaultStatus};

fn key(value: &str) -> Credential {
    Credential::Openai {
        secret: value.into(),
    }
}

const CODEX: &str = r#"#!/bin/sh
case "$*" in
 "login status") echo 'Not logged in'; exit 0 ;;
 '-c cli_auth_credentials_store="ephemeral" app-server --stdio') ;;
 *) exit 3 ;;
esac
read -r init
echo '{"id":1,"result":{}}'
read -r initialized
read -r credentials
case "$credentials" in
 *'account/login/start'*)
   case "$credentials" in
    *'"apiKey":"test-first"'*) model=first ;;
    *'"apiKey":"test-replacement"'*) model=second ;;
    *) exit 4 ;;
   esac ;;
 *) exit 5 ;;
esac
echo '{"id":"artisan-vault","result":{"type":"apiKey"}}'
read -r models
printf '{"id":2,"result":{"data":[{"id":"%s","isDefault":true}]}}\n' "$model"
"#;

#[tokio::test]
async fn vault_keys_survive_a_later_install_rotate_and_stop_at_revocation() {
    let (directory, initial, home) = codex_manager(CODEX);
    let engine = EngineId::Codex;
    let binary = initial.binary(engine).unwrap();
    let pending = directory.path().join("pending");
    std::fs::rename(&binary, &pending).unwrap();
    let engines = Engines::new(directory.path());
    engines
        .supply_vault("vault-a", key("test-first"))
        .await
        .unwrap();
    assert_eq!(engines.vault_status(engine), Some(VaultStatus::Saved));
    assert!(engines.vault_credential(engine).is_none());
    std::fs::rename(pending, binary).unwrap();
    engines
        .supply_vault("vault-a", key("test-first"))
        .await
        .unwrap();
    codex_until(&engines, "models for the vault key", |status| {
        matches!(status.install, InstallState::Installed { .. })
            && status.default_model.as_deref() == Some("first")
    })
    .await;
    assert!(!home.join(".codex/auth.json").exists());
    engines
        .supply_vault("vault-a", key("test-replacement"))
        .await
        .unwrap();
    codex_until(&engines, "models for the replacement key", |status| {
        status.default_model.as_deref() == Some("second")
    })
    .await;
    engines.clear_vault(engine, InactiveVault::Blocked);
    let status = engines.status(engine);
    assert!(status.models.is_empty());
    assert_eq!(status.sign_in, SignInState::SignedOut);
    assert_eq!(status.vault, Some(VaultStatus::Blocked));
    assert!(engines.vault_credential(engine).is_none());
}

#[tokio::test]
async fn a_pause_survives_restarts_but_only_for_the_same_account() {
    let (directory, engines, _home) = codex_manager(CODEX);
    let engine = EngineId::Codex;
    engines
        .supply_vault("vault-a", key("test-first"))
        .await
        .unwrap();
    assert!(engines.pause_vault(engine).unwrap());
    let restarted = Engines::new(directory.path());
    restarted
        .supply_vault("vault-a", key("test-replacement"))
        .await
        .unwrap();
    assert_eq!(restarted.vault_status(engine), Some(VaultStatus::Paused));
    assert!(restarted.vault_credential(engine).is_none());
    restarted
        .supply_vault("vault-b", key("test-replacement"))
        .await
        .unwrap();
    assert_eq!(
        restarted.vault_credential(engine),
        Some(key("test-replacement"))
    );
    restarted.resume_vault(engine).unwrap();
    restarted
        .supply_vault("vault-a", key("test-first"))
        .await
        .unwrap();
    assert_eq!(restarted.vault_credential(engine), Some(key("test-first")));
}

#[tokio::test]
async fn local_sessions_take_precedence_even_during_rotation_and_revocation() {
    let (_directory, engines, _home) = codex_manager("#!/bin/sh\necho 'Logged in'\n");
    let engine = EngineId::Codex;
    let local = engines.check_sign_in(engine).await;
    assert!(matches!(local, SignInState::SignedIn { .. }));
    for value in ["test-first", "test-replacement"] {
        engines.supply_vault("vault-a", key(value)).await.unwrap();
        assert_eq!(engines.status(engine).sign_in, local);
        assert!(engines.vault_credential(engine).is_none());
    }
    engines.clear_vault(engine, InactiveVault::Empty);
    assert_eq!(engines.status(engine).sign_in, local);
}
