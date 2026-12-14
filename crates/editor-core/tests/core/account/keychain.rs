#![cfg(target_os = "macos")]

use editor_core::{AccountPhase, Core, EditorFiles, StartupPrefetch};
use keyring::credential::{CredentialBuilderApi, CredentialPersistence};
use security_framework::os::macos::keychain::SecKeychain;
use std::fs;

#[derive(Debug)]
struct LockedKeychain;

impl CredentialBuilderApi for LockedKeychain {
    fn build(
        &self,
        _: Option<&str>,
        _: &str,
        _: &str,
    ) -> keyring::Result<Box<keyring::Credential>> {
        let interaction = SecKeychain::user_interaction_allowed()
            .expect("read the Keychain interaction setting during startup");
        assert!(
            !interaction,
            "startup must not prompt to unlock the Keychain"
        );
        let entry = keyring::mock::MockCredential::default();
        entry.set_error(keyring::Error::NoStorageAccess(Box::new(
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        )));
        Ok(Box::new(entry))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn persistence(&self) -> CredentialPersistence {
        CredentialPersistence::EntryOnly
    }
}

#[test]
fn locked_keychain_does_not_prompt_or_discard_the_session_on_startup() {
    keyring::set_default_credential_builder(Box::new(LockedKeychain));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("account.json");
    for saved in [r#"{"in_keychain":true}"#, r#"{"session_token":"legacy"}"#] {
        fs::write(&path, saved).unwrap();
        let files = EditorFiles {
            dir: directory.path().to_owned(),
        };
        let (core, errors) = Core::init_with_prefetch(files, StartupPrefetch::empty());
        assert!(errors.is_empty(), "{errors:?}");
        assert!(matches!(core.account().phase(), AccountPhase::Error { .. }));
        assert_eq!(fs::read_to_string(&path).unwrap(), saved);
        assert!(SecKeychain::user_interaction_allowed().unwrap());
    }
}
