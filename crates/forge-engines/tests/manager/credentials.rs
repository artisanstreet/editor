use super::*;
#[cfg(unix)]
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
    assert_eq!(
        files::load(EngineId::Claude, &home.join("another-profile")).unwrap(),
        Stored::Absent
    );
    files::remove(home, engine).unwrap();
    assert_eq!(settings(), serde_json::json!({"existing":true}));
    assert_eq!(files::load(engine, home).unwrap(), Stored::Absent);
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
        Stored::Present(first.clone())
    );
    assert!(matches!(
        engines
            .replace_credential(&pooled, None, Some(&rejected))
            .await,
        Err(AccessError::Rejected { .. })
    ));
    assert_eq!(engines.credential(&pooled).await.unwrap(), Stored::Absent);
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
        Stored::Present(next.clone())
    );
    assert_eq!(
        engines.credential(&slot).await.unwrap(),
        Stored::Present(first.clone())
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
        Stored::Present(first.clone())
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

#[test]
fn claude_session_exports_only_oauth_and_account_and_preserves_local_state() {
    let engine = EngineId::Claude;
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path();
    let claude_dir = home.join(".claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::write(
        claude_dir.join(".credentials.json"),
        r#"{"mcpOAuth":{"srv":{"accessToken":"local-mcp"}}}"#,
    )
    .unwrap();
    assert_eq!(files::load(engine, home).unwrap(), Stored::Absent);

    std::fs::write(
        claude_dir.join(".credentials.json"),
        r#"{"mcpOAuth":{"srv":{"accessToken":"local-mcp"}},"claudeAiOauth":{"accessToken":"oat-1","refreshToken":"ort-1","expiresAt":4102444800000,"scopes":["user:inference"],"subscriptionType":"max","rateLimitTier":"default_claude_max_20x","ignored":"private"}}"#,
    )
    .unwrap();
    std::fs::write(
        claude_dir.join(".claude.json"),
        r#"{"projects":{"/repo":{"trust":true}},"oauthAccount":{"emailAddress":"user@example.test","accountUuid":"acc-1","organizationUuid":"org-1","profileFetchedAt":12345}}"#,
    )
    .unwrap();

    let Stored::Present(loaded) = files::load(engine, home).unwrap() else {
        panic!("the Claude login was not exported");
    };
    assert!(!loaded.contents().expose().contains("local-mcp"));
    assert!(!loaded.contents().expose().contains("private"));
    assert!(!loaded.contents().expose().contains("profileFetchedAt"));
    assert!(loaded.contents().expose().contains("user@example.test"));
    assert_eq!(
        Login::parse(engine, loaded.contents().clone()).unwrap(),
        loaded
    );
    assert!(key(engine, home).is_none());

    let target = tempfile::tempdir().unwrap();
    let target_claude = target.path().join(".claude");
    std::fs::create_dir_all(&target_claude).unwrap();
    std::fs::write(
        target_claude.join(".credentials.json"),
        r#"{"mcpOAuth":{"other":{"accessToken":"keep-me"}}}"#,
    )
    .unwrap();
    std::fs::write(target_claude.join(".claude.json"), r#"{"numStartups":7}"#).unwrap();

    files::save(target.path(), &loaded).unwrap();
    let creds: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(target_claude.join(".credentials.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(creds["mcpOAuth"]["other"]["accessToken"], "keep-me");
    assert_eq!(creds["claudeAiOauth"]["accessToken"], "oat-1");
    let state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(target_claude.join(".claude.json")).unwrap())
            .unwrap();
    assert_eq!(state["numStartups"], 7);
    assert_eq!(state["oauthAccount"]["emailAddress"], "user@example.test");
    assert_eq!(
        files::load(engine, target.path()).unwrap(),
        Stored::Present(loaded.clone())
    );

    let api = Login::parse(engine, Secret::from("sk-ant-api-synthetic")).unwrap();
    files::save(target.path(), &api).unwrap();
    assert_eq!(key(engine, target.path()), Some(api.clone()));
    assert_eq!(
        files::load(engine, target.path()).unwrap(),
        Stored::Present(api)
    );
    let creds_after_key: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(target_claude.join(".credentials.json")).unwrap(),
    )
    .unwrap();
    assert!(creds_after_key.get("claudeAiOauth").is_none());
    assert_eq!(
        creds_after_key["mcpOAuth"]["other"]["accessToken"],
        "keep-me"
    );

    files::save(target.path(), &loaded).unwrap();
    assert!(key(engine, target.path()).is_none());
    files::remove(target.path(), engine).unwrap();
    assert_eq!(files::load(engine, target.path()).unwrap(), Stored::Absent);
    let state_after_remove: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(target_claude.join(".claude.json")).unwrap())
            .unwrap();
    assert_eq!(state_after_remove["numStartups"], 7);
    assert!(state_after_remove.get("oauthAccount").is_none());

    for invalid in [
        r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"ort-1"}}"#,
        r#"{"claudeAiOauth":{"accessToken":"oat-1","refreshToken":"   "}}"#,
        r#"{"other":true}"#,
    ] {
        Login::parse(engine, Secret::from(invalid)).unwrap_err();
    }
}

#[test]
fn antigravity_session_exports_oauth_and_toggles_gemini_provider() {
    let engine = EngineId::Antigravity;
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path();
    let cli_dir = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&cli_dir).unwrap();
    std::fs::write(
        cli_dir.join("settings.json"),
        r#"{"existing":true,"modelProvider":"gemini"}"#,
    )
    .unwrap();

    let raw = r#"{"token":{"access_token":"ya29-synthetic","token_type":"Bearer","refresh_token":"1//synthetic","expiry":"2026-12-18T19:00:00Z","expires_in":3599},"auth_method":"oauth","id_token_email":"user@example.test","ignored":"private"}"#;
    let session = Login::parse(engine, Secret::from(raw)).unwrap();
    assert!(!session.contents().expose().contains("private"));
    assert_eq!(
        Login::parse(engine, session.contents().clone()).unwrap(),
        session
    );

    files::save(home, &session).unwrap();
    assert!(key(engine, home).is_none());
    assert_eq!(
        files::load(engine, home).unwrap(),
        Stored::Present(session.clone())
    );
    let settings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(cli_dir.join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(settings, serde_json::json!({"existing":true}));

    let api = Login::parse(engine, Secret::from("gemini-key-synthetic")).unwrap();
    files::save(home, &api).unwrap();
    assert_eq!(key(engine, home), Some(api));
    assert!(!cli_dir.join("antigravity-oauth-token").exists());
    let settings: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(cli_dir.join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(
        settings,
        serde_json::json!({"existing":true,"modelProvider":"gemini"})
    );

    files::save(home, &session).unwrap();
    assert!(key(engine, home).is_none());
    files::remove(home, engine).unwrap();
    assert_eq!(files::load(engine, home).unwrap(), Stored::Absent);
    assert!(!cli_dir.join("antigravity-oauth-token").exists());

    for invalid in [
        r#"{"token":{"access_token":"","refresh_token":"1//synthetic"}}"#,
        r#"{"token":{"access_token":"ya29-synthetic","refresh_token":""}}"#,
        r#"{"other":true}"#,
    ] {
        Login::parse(engine, Secret::from(invalid)).unwrap_err();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_restored_claude_oauth_session_is_probed_for_primary_and_pooled_slots() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().unwrap();
    let layout = crate::install::Layout::new(folder.path());
    let engine = EngineId::Claude;
    let binary = layout
        .version_dir(engine, "1.0.0")
        .join(crate::engines::host_spec(engine).artifact.unwrap().entry);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(
        &binary,
        r#"#!/bin/sh
if [ -f "$CLAUDE_CONFIG_DIR/.credentials.json" ] && grep -q claudeAiOauth "$CLAUDE_CONFIG_DIR/.credentials.json"; then
  echo '{"loggedIn":true,"email":"user@example.test","subscriptionType":"max"}'
else
  echo '{"loggedIn":false}'
fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    crate::install::switch(&layout, engine, "1.0.0").unwrap();
    let engines = Engines::new(folder.path());
    let slot = Slot::primary(engine);
    let pooled = Slot::pooled(engine, AccountId::new("aabbccddeeff".to_owned())).unwrap();
    let session = Login::parse(
        engine,
        Secret::from(
            r#"{"claudeAiOauth":{"accessToken":"oat-1","refreshToken":"ort-1"},"oauthAccount":{"emailAddress":"user@example.test"}}"#,
        ),
    )
    .unwrap();
    engines
        .replace_credential(&slot, None, Some(&session))
        .await
        .unwrap();
    assert!(matches!(
        engines.status(engine).sign_in,
        SignInState::SignedIn {
            account: Some(ref email),
            ..
        } if email == "user@example.test"
    ));
    engines
        .replace_credential(&pooled, None, Some(&session))
        .await
        .unwrap();
    assert_eq!(engines.status(engine).accounts.len(), 1);
    engines
        .replace_credential(&pooled, Some(&session), None)
        .await
        .unwrap();
    assert!(engines.status(engine).accounts.is_empty());
    engines
        .replace_credential(&slot, Some(&session), None)
        .await
        .unwrap();
    assert_eq!(engines.status(engine).sign_in, SignInState::SignedOut);
}

#[test]
fn a_claude_login_blanked_by_a_rejected_refresh_reads_as_revoked() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path();
    let config = home.join(".claude");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"","refreshToken":"","expiresAt":0,"scopes":["user:inference"],"subscriptionType":"max"}}"#,
    )
    .unwrap();
    assert_eq!(
        files::load(EngineId::Claude, home).unwrap(),
        Stored::Revoked
    );
    std::fs::write(
        config.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"oat-1","refreshToken":""}}"#,
    )
    .unwrap();
    assert!(matches!(
        files::load(EngineId::Claude, home),
        Err(AccessError::Unsupported { .. })
    ));
}

fn chatgpt(expires: i64, last_refresh: &str, account: &str) -> Login {
    use base64::Engine as _;
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::json!({ "exp": expires }).to_string());
    let token = format!("eyJhbGciOiJSUzI1NiJ9.{claims}.c2ln");
    let cache = serde_json::json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "id_token": token,
            "access_token": token,
            "refresh_token": "rt-1",
            "account_id": account,
        },
        "last_refresh": last_refresh,
    });
    Login::parse(EngineId::Codex, Secret::new(cache.to_string())).unwrap()
}

fn claude(expires_at: i64, account: &str) -> Login {
    Login::parse(
        EngineId::Claude,
        Secret::new(
            serde_json::json!({
                "claudeAiOauth": {"accessToken": format!("oat-{expires_at}"), "refreshToken": "ort", "expiresAt": expires_at},
                "oauthAccount": {"accountUuid": account},
            })
            .to_string(),
        ),
    )
    .unwrap()
}

#[test]
fn logins_report_when_they_need_renewal_and_which_copy_of_an_account_is_newer() {
    use std::cmp::Ordering;
    let hour: i64 = 3_600_000;
    let session = claude(10 * hour, "acc-1");
    assert_eq!(session.expires_at(), Some(10 * hour));
    assert_eq!(session.renews_at(), Some(10 * hour - hour / 2));
    assert_eq!(
        session.age_against(&claude(12 * hour, "acc-1")),
        Some(Ordering::Less)
    );
    assert_eq!(session.age_against(&claude(12 * hour, "acc-2")), None);
    assert_eq!(
        Login::parse(EngineId::Claude, Secret::from("sk-ant-api-synthetic"))
            .unwrap()
            .renews_at(),
        None
    );

    let day = 24 * hour;
    let expires = 1_800_000_000;
    let fresh = chatgpt(expires, "2027-01-15T00:00:00Z", "acct");
    assert_eq!(fresh.expires_at(), Some(expires * 1000));
    assert_eq!(fresh.renews_at(), Some(expires * 1000 - day));
    let stale = chatgpt(expires, "2026-12-01T00:00:00Z", "acct");
    assert_eq!(stale.renews_at(), Some(1_796_083_200_000 + 7 * day));
    assert_eq!(
        stale.age_against(&chatgpt(expires + 60, "2026-12-01T00:00:00Z", "acct")),
        Some(Ordering::Less)
    );

    let google = Login::parse(
        EngineId::Antigravity,
        Secret::from(
            r#"{"token":{"access_token":"ya29-a","refresh_token":"1//r","expiry":"2026-12-20T21:00:00.5+01:00"},"id_token_email":"a@example.test"}"#,
        ),
    )
    .unwrap();
    assert_eq!(google.expires_at(), Some(1_797_796_800_500));
    assert_eq!(google.renews_at(), None);
}
