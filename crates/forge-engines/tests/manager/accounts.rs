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

async fn next_status(
    changes: &mut broadcast::Receiver<crate::EngineChange>,
) -> tokio::time::Instant {
    changes.recv().await.unwrap();
    tokio::time::Instant::now()
}

#[tokio::test(start_paused = true)]
async fn a_failed_usage_read_is_retried_a_minute_later_without_waking_in_between() {
    let (_directory, engines) = claude_that_cannot_report_usage();
    let mut changes = engines.subscribe();
    let refresher = engines.clone();
    let refreshing = tokio::spawn(async move { refresher.keep_usage_fresh().await });

    let first = next_status(&mut changes).await;
    let retried = next_status(&mut changes).await;
    let again = next_status(&mut changes).await;

    assert_eq!(retried - first, Duration::from_mins(1));
    assert_eq!(again - retried, Duration::from_mins(1));
    refreshing.abort();
}

fn opencode_that_cannot_list_models() -> (tempfile::TempDir, Engines) {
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
    let (_directory, engines) = opencode_that_cannot_list_models();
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
 "auth status") printf '{"loggedIn":true,"email":"%s"}\n' "$(cat "$PWD/account")" ;;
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
#[expect(
    clippy::float_cmp,
    reason = "the percentages are parsed from exact integers"
)]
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
