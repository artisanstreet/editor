use super::*;
use artisan_api::AccountId;

#[test]
fn codex_exports_only_the_active_authentication_material() {
    let engine = EngineId::Codex;
    let key = Login::parse(
        engine,
        Secret::from(r#"{"OPENAI_API_KEY":"synthetic","unrelated":"private"}"#),
    )
    .unwrap();
    let same = Login::parse(
        engine,
        Secret::from(r#"{"auth_mode":"apikey","OPENAI_API_KEY":"synthetic"}"#),
    )
    .unwrap();
    assert_eq!(key, same);
    assert!(!key.contents().expose().contains("private"));
    let cache = Secret::from(
        r#"{"auth_mode":"chatgpt","tokens":{"account_id":"account","id_token":"id","access_token":"access","refresh_token":"refresh","ignored":"private"},"last_refresh":"2026-12-15T08:30:00Z"}"#,
    );
    let chat = Login::parse(engine, cache).unwrap();
    assert!(!chat.contents().expose().contains("private"));
    assert!(chat.contents().expose().contains("refresh_token"));
    assert_eq!(Login::parse(engine, chat.contents().clone()).unwrap(), chat);
    assert_ne!(key.fingerprint(), chat.fingerprint());
    for invalid in [
        r#"{"OPENAI_API_KEY":""}"#,
        r#"{"auth_mode":"agentIdentity","OPENAI_API_KEY":"private"}"#,
        r#"{"tokens":{}}"#,
    ] {
        Login::parse(engine, Secret::from(invalid)).unwrap_err();
    }
}

#[test]
fn opencode_normalizes_export_order_and_excludes_nonportable_account_types() {
    let api = serde_json::json!({"id":"cred_b","label":"Work","integrationID":"openai","active":true,"value":{"type":"key","key":"fixture"}});
    let session = serde_json::json!({"id":"cred_a","label":"Console","integrationID":"opencode","active":true,
        "value":{"type":"oauth","methodID":"device","access":"fixture","refresh":"replacement","expires":12000}});
    let decode = |entries: serde_json::Value| {
        Login::parse(EngineId::OpenCode, Secret::new(entries.to_string()))
    };
    let first = decode(serde_json::json!([api, session])).unwrap();
    assert_eq!(first, decode(serde_json::json!([session, api])).unwrap());
    let mut unsupported = session;
    unsupported["integrationID"] = "anthropic".into();
    decode(serde_json::json!([unsupported])).unwrap_err();
    let mut other = api;
    other["value"]["type"] = "external".into();
    decode(serde_json::json!([other])).unwrap_err();
}

#[test]
fn replacing_the_opencode_key_preserves_other_accounts_and_activates_the_right_login() {
    let current = serde_json::json!([
        {"id":"cred_1","integrationID":"opencode","active":true,"label":"OpenCode","value":{"type":"key","key":"old"}},
        {"id":"cred_2","integrationID":"opencode","active":false,"label":"Work","value":{"type":"key","key":"work"}},
        {"id":"cred_3","integrationID":"other","active":true,"label":"Other","value":{"type":"key","key":"other"}}
    ]);
    let login = Login::parse(EngineId::OpenCode, Secret::new(current.to_string())).unwrap();
    let updated = opencode::api_key(Some(&login), &Secret::from("new")).unwrap();
    let snapshot = |login: &Login| {
        let mut values: Vec<serde_json::Value> =
            serde_json::from_str(login.contents().expose()).unwrap();
        values.sort_by(|a, b| a["label"].as_str().cmp(&b["label"].as_str()));
        values
            .into_iter()
            .map(|v| {
                (
                    v["value"]["key"].as_str().unwrap().to_owned(),
                    v["active"].as_bool().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        snapshot(&updated),
        [
            ("new".to_owned(), true),
            ("other".to_owned(), true),
            ("work".to_owned(), false)
        ]
    );
    assert_eq!(
        opencode::api_key(Some(&updated), &Secret::from("new")).unwrap(),
        updated
    );
    let reused = opencode::api_key(Some(&updated), &Secret::from("work")).unwrap();
    assert_eq!(
        snapshot(&reused),
        [
            ("new".to_owned(), false),
            ("other".to_owned(), true),
            ("work".to_owned(), true)
        ]
    );
    let mut conflicting = current;
    conflicting[1]["active"] = true.into();
    Login::parse(EngineId::OpenCode, Secret::new(conflicting.to_string())).unwrap_err();
}

#[test]
fn gemini_provider_is_enabled_with_the_key_and_unrelated_settings_survive_sign_out() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path();
    let path = home.join(".gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"existing":true}"#).unwrap();
    let engine = EngineId::Antigravity;
    let login = Login::parse(engine, Secret::from("fake-without-provider-access")).unwrap();
    files::save(home, &login).unwrap();
    let settings =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        settings(),
        serde_json::json!({"existing":true,"modelProvider":"gemini"})
    );
    let command = crate::account::engine_command(engine, Path::new("agy"), home);
    assert!(
        command
            .as_std()
            .get_envs()
            .any(|(key, value)| key == "GEMINI_API_KEY"
                && value == Some(login.contents().expose().as_ref()))
    );
    assert!(
        files::load(EngineId::Claude, &home.join("another-profile"))
            .unwrap()
            .is_none()
    );
    files::remove(home, engine).unwrap();
    assert_eq!(settings(), serde_json::json!({"existing":true}));
    assert!(files::load(engine, home).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn linked_logins_and_config_directories_are_never_exported_or_overwritten() {
    use std::os::unix::fs::symlink;
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("home");
    let external = folder.path().join("personal");
    std::fs::create_dir_all(&external).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let raw = r#"{"OPENAI_API_KEY":"personal"}"#;
    std::fs::write(external.join("auth.json"), raw).unwrap();
    let engine = EngineId::Codex;
    let login = Login::parse(engine, Secret::from(r#"{"OPENAI_API_KEY":"managed"}"#)).unwrap();
    let protected = || {
        assert!(matches!(
            files::load(engine, &home),
            Err(AccessError::Linked { .. })
        ));
        assert!(matches!(
            files::save(&home, &login),
            Err(AccessError::Linked { .. })
        ));
        assert!(matches!(
            files::remove(&home, engine),
            Err(AccessError::Linked { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(external.join("auth.json")).unwrap(),
            raw
        );
    };
    let dir = home.join(".codex");
    symlink(&external, &dir).unwrap();
    protected();
    std::fs::remove_file(&dir).unwrap();
    std::fs::create_dir(&dir).unwrap();
    symlink(external.join("auth.json"), dir.join("auth.json")).unwrap();
    protected();
    std::fs::remove_file(dir.join("auth.json")).unwrap();
    std::fs::hard_link(external.join("auth.json"), dir.join("auth.json")).unwrap();
    protected();
}

#[cfg(unix)]
fn codex_install(data: &Path) -> Engines {
    use std::os::unix::fs::PermissionsExt as _;
    let layout = crate::install::Layout::new(data);
    let engine = EngineId::Codex;
    let binary = layout
        .version_dir(engine, "1.0.0")
        .join(crate::engines::host_spec(engine).artifact.unwrap().entry);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, r#"#!/bin/sh
if [ -f "$CODEX_HOME/auth.json" ] && ! grep -q rejected "$CODEX_HOME/auth.json"; then echo "Logged in using an API key"; else echo "Not logged in"; exit 1; fi
"#).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    crate::install::switch(&layout, engine, "1.0.0").unwrap();
    Engines::new(data)
}

#[cfg(unix)]
#[tokio::test]
async fn a_restored_codex_login_is_probed_and_an_intervening_local_sign_in_wins() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().unwrap();
    let engines = codex_install(folder.path());
    let engine = EngineId::Codex;
    let slot = Slot::primary(engine);
    let pooled = Slot::pooled(engine, AccountId::new("ffeeaabbccdd".to_owned())).unwrap();
    let first = Login::parse(engine, Secret::from(r#"{"OPENAI_API_KEY":"first"}"#)).unwrap();
    let next = Login::parse(engine, Secret::from(r#"{"OPENAI_API_KEY":"second"}"#)).unwrap();
    engines
        .replace_credential(&slot, None, Some(&first))
        .await
        .unwrap();
    assert!(matches!(
        engines.status(engine).sign_in,
        SignInState::SignedIn { .. }
    ));
    let rejected = Login::parse(engine, Secret::from(r#"{"OPENAI_API_KEY":"rejected"}"#)).unwrap();
    assert!(matches!(
        engines
            .replace_credential(&slot, Some(&first), Some(&rejected))
            .await,
        Err(AccessError::Rejected { .. })
    ));
    assert_eq!(
        engines.credential(&slot).await.unwrap(),
        Some(first.clone())
    );
    assert!(matches!(
        engines
            .replace_credential(&pooled, None, Some(&rejected))
            .await,
        Err(AccessError::Rejected { .. })
    ));
    assert!(engines.credential(&pooled).await.unwrap().is_none());
    assert!(engines.status(engine).accounts.is_empty());
    assert_eq!(
        std::fs::metadata(engines.home(engine).join(".codex/auth.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(matches!(
        engines.replace_credential(&slot, None, Some(&next)).await,
        Err(AccessError::Changed { .. })
    ));
    engines
        .replace_credential(&pooled, None, Some(&next))
        .await
        .unwrap();
    assert_eq!(
        engines.credential(&pooled).await.unwrap(),
        Some(next.clone())
    );
    assert_eq!(
        engines.credential(&slot).await.unwrap(),
        Some(first.clone())
    );
    engines
        .replace_credential(&slot, Some(&first), Some(&next))
        .await
        .unwrap();
    assert!(matches!(
        engines.replace_credential(&slot, Some(&first), None).await,
        Err(AccessError::Changed { .. })
    ));
    engines
        .replace_credential(&pooled, Some(&next), None)
        .await
        .unwrap();
    assert!(engines.status(engine).accounts.is_empty());
    engines
        .replace_credential(&slot, Some(&next), None)
        .await
        .unwrap();
    assert_eq!(engines.status(engine).sign_in, SignInState::SignedOut);
}

#[cfg(unix)]
#[tokio::test]
async fn removing_and_restoring_an_account_reaches_other_engine_managers() {
    let folder = tempfile::tempdir().unwrap();
    let engines = codex_install(folder.path());
    let engine = EngineId::Codex;
    let pooled = Slot::pooled(engine, AccountId::new("ffeeaabbccdd".to_owned())).unwrap();
    let first = Login::parse(engine, Secret::from(r#"{"OPENAI_API_KEY":"first"}"#)).unwrap();
    engines
        .replace_credential(&pooled, None, Some(&first))
        .await
        .unwrap();
    let reloaded = Engines::new(folder.path());
    assert_eq!(reloaded.status(engine).accounts.len(), 1);
    assert_eq!(
        reloaded.credential(&pooled).await.unwrap(),
        Some(first.clone())
    );
    reloaded
        .replace_credential(&pooled, Some(&first), None)
        .await
        .unwrap();
    engines.reconcile_login(&pooled).unwrap();
    assert!(engines.status(engine).accounts.is_empty());
    reloaded
        .replace_credential(&pooled, None, Some(&first))
        .await
        .unwrap();
    engines.reconcile_login(&pooled).unwrap();
    assert_eq!(engines.status(engine).accounts.len(), 1);
}
