use super::*;
use crate::engines::host_spec;
use crate::install::{self, Layout};
use std::os::unix::fs::PermissionsExt as _;
use test_support::wait::{LIVENESS, within};

fn claude_that_cannot_report_usage() -> (tempfile::TempDir, Engines) {
    let directory = tempfile::tempdir().unwrap();
    let layout = Layout::new(directory.path());
    let engine = EngineId::Claude;
    std::fs::create_dir_all(layout.home(engine)).unwrap();
    let binary = layout
        .version_dir(engine, "1.0.0")
        .join(host_spec(engine).artifact.unwrap().entry);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, "").unwrap();
    install::switch(&layout, engine, "1.0.0").unwrap();
    let engines = Engines::new(directory.path());
    (directory, engines)
}

async fn next_failed_claude_read(
    changes: &mut broadcast::Receiver<crate::EngineChange>,
) -> tokio::time::Instant {
    within("Claude usage probe", Duration::from_mins(2), async {
        loop {
            if let crate::EngineChange::Usage {
                engine: EngineId::Claude,
                usage,
            } = changes.recv().await.unwrap()
            {
                assert!(usage.is_none(), "the fixture must fail to report usage");
                return tokio::time::Instant::now();
            }
        }
    })
    .await
}

#[tokio::test(start_paused = true)]
async fn a_failed_usage_read_is_retried_a_minute_later_without_waking_in_between() {
    let (_directory, engines) = claude_that_cannot_report_usage();
    let mut changes = engines.subscribe();
    let refresher = engines.clone();
    let refreshing = tokio::spawn(async move { refresher.keep_usage_fresh().await });

    let first = next_failed_claude_read(&mut changes).await;
    engines.publish_usage(EngineId::Codex, None, false);
    let retried = next_failed_claude_read(&mut changes).await;
    let again = next_failed_claude_read(&mut changes).await;

    assert_eq!(retried - first, Duration::from_mins(1));
    assert_eq!(again - retried, Duration::from_mins(1));
    refreshing.abort();
}

fn opencode_catalog() -> (tempfile::TempDir, Engines) {
    let directory = tempfile::tempdir().unwrap();
    let layout = Layout::new(directory.path());
    let engine = EngineId::OpenCode;
    std::fs::create_dir_all(layout.home(engine)).unwrap();
    let binary = layout
        .version_dir(engine, "1.0.0")
        .join(host_spec(engine).artifact.unwrap().entry);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, "").unwrap();
    install::switch(&layout, engine, "1.0.0").unwrap();
    let engines = Engines::new(directory.path());
    (directory, engines)
}

#[tokio::test]
async fn a_cold_opencode_catalog_still_offers_the_configured_local_models() {
    let (directory, engines) = opencode_catalog();
    let engine = EngineId::OpenCode;
    let layout = Layout::new(directory.path());
    let binary = layout
        .version_dir(engine, "1.0.0")
        .join(host_spec(engine).artifact.unwrap().entry);
    std::fs::write(&binary,
        r#"#!/bin/sh
case "$*" in
 "api --standalone model.list" | "api --standalone integration.list") printf '{"data":[]}\n' ;;
 "models --standalone") printf 'lmstudio/team/local-v2\nollama/code:latest\nlmstudio/team/local-v2\n/partial\nno model\nopencode/flint-v1.1-free\n' ;;
 *) exit 1 ;;
esac
"#,
    ).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cache = layout.home(engine).join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(
        cache.join("models-dev.json"),
        r#"{"contexts":{},"names":{"opencode/flint-v1.1-free":"Flint 1.1 Free"}}"#,
    )
    .unwrap();
    engines.refresh_models(engine).await.unwrap();
    let status = engines.status(engine);
    let ids: Vec<_> = status
        .models
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "lmstudio/team/local-v2",
            "ollama/code:latest",
            "opencode/flint-v1.1-free"
        ]
    );
    assert_eq!(status.models[0].group.as_deref(), Some("lmstudio"));
    assert_eq!(status.models[0].name, "team/local v2");
    assert_eq!(status.models[2].name, "Flint 1.1 Free");
    assert!(!status.models[0].supports_images);
}

async fn next_discovery_attempt(
    changes: &mut broadcast::Receiver<crate::EngineChange>,
) -> tokio::time::Instant {
    within(
        "a model discovery attempt",
        Duration::from_mins(10),
        async {
            loop {
                if let crate::EngineChange::Discovery {
                    discovery: artisan_api::DiscoveryState::Refreshing { .. },
                    ..
                } = changes.recv().await.unwrap()
                {
                    return tokio::time::Instant::now();
                }
            }
        },
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn a_failed_model_discovery_keeps_retrying_and_backs_off() {
    let (_directory, engines) = opencode_catalog();
    let mut changes = engines.subscribe();
    let retrier = engines.clone();
    let retrying = tokio::spawn(async move { retrier.keep_models_discovered().await });

    engines
        .refresh_models(EngineId::OpenCode)
        .await
        .unwrap_err();
    let first = next_discovery_attempt(&mut changes).await;
    let second = next_discovery_attempt(&mut changes).await;
    let third = next_discovery_attempt(&mut changes).await;
    let fourth = next_discovery_attempt(&mut changes).await;

    assert_eq!(second - first, Duration::from_secs(15));
    assert_eq!(third - second, Duration::from_secs(30));
    assert_eq!(fourth - third, Duration::from_mins(1));
    retrying.abort();
}

fn claude_that_switches_accounts_on_login() -> (tempfile::TempDir, Engines, std::path::PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let layout = Layout::new(directory.path());
    let engine = EngineId::Claude;
    let home = layout.home(engine);
    std::fs::create_dir_all(&home).unwrap();
    let binary = layout
        .version_dir(engine, "1.0.0")
        .join(host_spec(engine).artifact.unwrap().entry);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(
        &binary,
        r#"#!/bin/sh
case "$*" in
 "auth status")
   if [ -s "$PWD/account" ]; then
     printf '{"loggedIn":true,"email":"%s"}\n' "$(cat "$PWD/account")"
   else
     printf '{"loggedIn":false}\n'
     exit 1
   fi ;;
 "-p --input-format stream-json"*)
   read -r request
   printf x >> "$PWD/command-starts"
   printf '%s\n' '{"type":"control_response","response":{"request_id":"artisan-commands","response":{"commands":[{"name":"/restore"}]}}}' ;;
 "auth login") cp "$PWD/next-account" "$PWD/account"; cp "$PWD/next-percentage" "$PWD/percentage" ;;
 "-p /usage"*) printf '{"result":"Current week (all models): %s%% used \302\267 resets Oct 13, 9:59pm (UTC)"}\n' "$(cat "$PWD/percentage")" ;;
 *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(home.join("account"), "first@example.test").unwrap();
    std::fs::write(home.join("percentage"), "34").unwrap();
    install::switch(&layout, engine, "1.0.0").unwrap();
    let engines = Engines::new(directory.path());
    (directory, engines, home)
}

#[tokio::test]
async fn signed_out_wsl_retries_wait_for_models_before_starting_claude_for_commands() {
    let (directory, mut engines, home) = claude_that_switches_accounts_on_login();
    std::sync::Arc::get_mut(&mut engines.inner).unwrap().http = reqwest::Client::builder()
        .unix_socket(directory.path().join("offline"))
        .build()
        .unwrap();
    let engine = EngineId::Claude;
    let starts = home.join("command-starts");
    std::fs::remove_file(home.join("account")).unwrap();
    assert_eq!(engines.check_sign_in(engine).await, SignInState::SignedOut);

    engines.refresh_models(engine).await.unwrap_err();
    assert_eq!(std::fs::read(&starts).unwrap(), b"x");
    engines.retry_models(engine, Host::Wsl).await.unwrap_err();
    assert_eq!(std::fs::read(&starts).unwrap(), b"x");

    let cache = home.join(".claude/cache/model-catalog");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(
        cache.join("served-cc.json"),
        r#"{"catalog":{"surface":"cc","config":{"id":"cc","models":[{"id":"recovered"}]}}}"#,
    )
    .unwrap();
    let models = engines.retry_models(engine, Host::Wsl).await.unwrap();
    assert_eq!(models[0].id, "recovered");
    assert!(
        engines
            .commands(engine)
            .iter()
            .any(|command| command.name == "restore")
    );
    assert_eq!(std::fs::read(&starts).unwrap(), b"xx");

    std::fs::remove_file(cache.join("served-cc.json")).unwrap();
    engines
        .retry_models(engine, Host::Native)
        .await
        .unwrap_err();
    assert_eq!(std::fs::read(&starts).unwrap(), b"xxx");
    std::fs::write(home.join("account"), "back@example.test").unwrap();
    assert!(matches!(
        engines.check_sign_in(engine).await,
        SignInState::SignedIn { .. }
    ));
    engines.retry_models(engine, Host::Wsl).await.unwrap_err();
    assert_eq!(std::fs::read(&starts).unwrap(), b"xxxx");
}

#[tokio::test]
async fn a_signed_out_claude_account_stops_waking_wsl_and_resumes_after_sign_in() {
    let (_directory, engines, home) = claude_that_switches_accounts_on_login();
    let engine = EngineId::Claude;
    std::fs::remove_file(home.join("account")).unwrap();
    assert_eq!(engines.check_sign_in(engine).await, SignInState::SignedOut);
    engines.inner.usage.unreadable(engine);
    assert!(engines.usage_deadline(Host::Native).is_some());
    assert_eq!(engines.usage_deadline(Host::Wsl), None);

    std::fs::write(home.join("account"), "back@example.test").unwrap();
    assert!(matches!(
        engines.check_sign_in(engine).await,
        SignInState::SignedIn { .. }
    ));
    assert!(engines.usage_deadline(Host::Wsl).is_some());
    let limits = engines.refresh_usage(engine, true).await.unwrap();
    assert_eq!(limits.windows[0].used_percent, 34.0);
}

#[tokio::test]
async fn an_active_primary_account_does_not_restart_usage_probes_for_a_signed_out_wsl_account() {
    let (directory, original, primary) = claude_that_switches_accounts_on_login();
    drop(original);
    let engine = EngineId::Claude;
    let folder = Layout::new(directory.path()).pooled_accounts(engine);
    let (id, home) = crate::pool::create(engine, &folder, &primary).unwrap();
    std::fs::write(home.join("percentage"), "61").unwrap();
    let engines = Engines::new(directory.path());
    let binary = engines.binary(engine).unwrap();
    let pooled = engines.pooled_accounts(engine).pop().unwrap();
    assert_eq!(pooled.id, id);
    engines.check_sign_in(engine).await;
    pooled.sign_in.check(&binary).await;
    assert_eq!(pooled.sign_in.state(), SignInState::SignedOut);
    assert!(engines.usage_deadline(Host::Wsl).is_some());
    assert_eq!(engines.pooled_usage_due_at(Host::Wsl), None);
    engines
        .refresh_due_pooled_usage(
            Host::Wsl,
            tokio::time::Instant::now() + Duration::from_mins(1),
        )
        .await;
    assert!(pooled.usage.cached(engine).is_none());

    std::fs::write(home.join("account"), "active@example.test").unwrap();
    pooled.sign_in.check(&binary).await;
    assert!(engines.pooled_usage_due_at(Host::Wsl).is_some());
    engines
        .refresh_due_pooled_usage(
            Host::Wsl,
            tokio::time::Instant::now() + Duration::from_mins(1),
        )
        .await;
    assert_eq!(
        pooled.usage.cached(engine).unwrap().windows[0].used_percent,
        61.0
    );
}

#[tokio::test]
async fn a_newly_added_account_shows_its_own_usage_without_waiting_for_the_refresher() {
    let (_directory, engines, home) = claude_that_switches_accounts_on_login();
    let engine = EngineId::Claude;
    engines.check_sign_in(engine).await;
    let first = engines.refresh_usage(engine, true).await.unwrap();
    assert_eq!(first.windows[0].used_percent, 34.0);
    std::fs::write(home.join("next-account"), "second@example.test").unwrap();
    std::fs::write(home.join("next-percentage"), "15").unwrap();
    let mut changes = engines.subscribe();

    engines.login(engine).unwrap();

    within("the second account's usage", LIVENESS, async {
        loop {
            let status = engines.status(engine);
            let signed_in_as_second = matches!(
                &status.sign_in,
                SignInState::SignedIn { account: Some(account), .. } if account == "second@example.test"
            );
            let usage = status
                .usage
                .as_ref()
                .map(|usage| usage.windows[0].used_percent);
            if signed_in_as_second && usage == Some(15.0) {
                break;
            }
            assert!(
                !signed_in_as_second || usage != Some(34.0),
                "the second account showed the first account's usage"
            );
            match changes.recv().await {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => {
                    panic!("the engines stopped publishing")
                }
            }
        }
    })
    .await;
}

fn claude_keeping_its_login_in_the_config_folder() -> (tempfile::TempDir, Engines) {
    let directory = tempfile::tempdir().unwrap();
    let layout = Layout::new(directory.path());
    let engine = EngineId::Claude;
    let config = layout.home(engine).join(".claude");
    std::fs::create_dir_all(&config).unwrap();
    let binary = layout
        .version_dir(engine, "1.0.0")
        .join(host_spec(engine).artifact.unwrap().entry);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(
        &binary,
        r#"#!/bin/sh
login="$CLAUDE_CONFIG_DIR/.credentials.json"
case "$*" in
 "auth status") printf '{"loggedIn":true,"email":"%s","subscriptionType":"pro"}\n' "$(head -n1 "$login")" ;;
 "auth login") cp "$CLAUDE_CONFIG_DIR/next-login" "$login" ;;
 "-p /usage"*) printf '{"result":"Current week (all models): %s%% used \302\267 resets Oct 13, 9:59pm (UTC)"}\n' "$(tail -n1 "$login")" ;;
 *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(config.join(".credentials.json"), "first@example.test\n34\n").unwrap();
    std::fs::write(config.join("next-login"), "second@example.test\n15\n").unwrap();
    install::switch(&layout, engine, "1.0.0").unwrap();
    let engines = Engines::new(directory.path());
    (directory, engines)
}

fn signed_in_as(sign_in: &SignInState) -> Option<&str> {
    match sign_in {
        SignInState::SignedIn {
            account: Some(account),
            ..
        } => Some(account),
        SignInState::Unknown
        | SignInState::SignedOut
        | SignInState::LoggingIn { .. }
        | SignInState::SignedIn { account: None, .. }
        | SignInState::Failed { .. } => None,
    }
}

#[tokio::test]
async fn an_added_account_signs_in_beside_the_first_and_both_keep_their_own_usage() {
    let (directory, engines) = claude_keeping_its_login_in_the_config_folder();
    let engine = EngineId::Claude;
    engines.check_sign_in(engine).await;
    engines.refresh_usage(engine, true).await.unwrap();
    let mut changes = engines.subscribe();

    let added = engines.add_account(engine).unwrap();

    within("the added account's usage", LIVENESS, async {
        loop {
            let status = engines.status(engine);
            let pooled = status.accounts.iter().find(|account| account.id == added);
            let pooled_usage = pooled
                .and_then(|account| account.usage.as_ref())
                .map(|usage| usage.windows[0].used_percent);
            if pooled.and_then(|account| signed_in_as(&account.sign_in))
                == Some("second@example.test")
                && pooled_usage == Some(15.0)
            {
                assert_eq!(signed_in_as(&status.sign_in), Some("first@example.test"));
                assert_eq!(status.usage.unwrap().windows[0].used_percent, 34.0);
                assert_eq!(
                    pooled.unwrap().sign_in,
                    SignInState::SignedIn {
                        account: Some("second@example.test".to_owned()),
                        plan: Some(artisan_api::PlanReading::Known {
                            plan: artisan_api::Plan::ClaudePro
                        }),
                    }
                );
                break;
            }
            match changes.recv().await {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => {
                    panic!("the engines stopped publishing")
                }
            }
        }
    })
    .await;

    let restarted = Engines::new(directory.path());
    assert_eq!(
        restarted
            .status(engine)
            .accounts
            .iter()
            .map(|account| account.id.clone())
            .collect::<Vec<_>>(),
        vec![added.clone()]
    );

    let second = artisan_api::Seat::Pooled {
        account: added.clone(),
    };
    assert_eq!(
        engines
            .seat_account(engine, &artisan_api::Seat::Primary)
            .as_deref(),
        Some("first@example.test")
    );
    assert_eq!(
        engines.seat_account(engine, &second).as_deref(),
        Some("second@example.test")
    );
    engines.remove_account(engine, &added).unwrap();
    assert_eq!(engines.seat_account(engine, &second), None);
    assert_eq!(
        engines.status(engine).accounts,
        <[artisan_api::AccountStatus; 0]>::default()
    );
    assert_eq!(
        Engines::new(directory.path()).status(engine).accounts,
        <[artisan_api::AccountStatus; 0]>::default()
    );
    assert_eq!(
        std::fs::read_to_string(
            Layout::new(directory.path())
                .home(engine)
                .join(".claude/.credentials.json")
        )
        .unwrap(),
        "first@example.test\n34\n"
    );
}

#[tokio::test]
async fn an_account_switched_out_of_the_pool_never_takes_a_turn_until_switched_back() {
    let (directory, engines) = claude_keeping_its_login_in_the_config_folder();
    let engine = EngineId::Claude;
    engines.check_sign_in(engine).await;
    engines.refresh_usage(engine, true).await.unwrap();
    let mut changes = engines.subscribe();
    let added = engines.add_account(engine).unwrap();
    within("both accounts to take turns", LIVENESS, async {
        while engines.candidates(engine).len() < 2 {
            changes.recv().await.unwrap();
        }
    })
    .await;
    let seats = |engines: &Engines| {
        engines
            .candidates(engine)
            .into_iter()
            .map(|candidate| candidate.seat)
            .collect::<Vec<_>>()
    };
    let pooled = artisan_api::Seat::Pooled { account: added };

    engines
        .set_pooling(
            engine,
            &artisan_api::Seat::Primary,
            artisan_api::Pooling::Excluded,
        )
        .unwrap();

    assert_eq!(seats(&engines), vec![pooled.clone()]);
    assert_eq!(
        Engines::new(directory.path())
            .status(engine)
            .primary_pooling,
        artisan_api::Pooling::Excluded,
        "the switch survives a restart"
    );
    engines
        .set_pooling(
            engine,
            &artisan_api::Seat::Primary,
            artisan_api::Pooling::Included,
        )
        .unwrap();
    assert_eq!(seats(&engines), vec![artisan_api::Seat::Primary, pooled]);
}
