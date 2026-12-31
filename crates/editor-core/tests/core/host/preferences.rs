use artisan_api::{
    EngineConfig, EngineId,
    tls::{Identity, fingerprint},
};
use editor_core::{ForgeClient, HostConfig, HostId, HostKind};
use std::time::Duration;

#[test]
fn a_model_choice_forge_did_not_save_stays_chosen_with_a_retry() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(directory.path());
    let identity = Identity::generate("picker-test").expect("identity");
    let pin = fingerprint(identity.certificate_der().expect("certificate").as_ref());
    let refusing = test_support::net::ClosingListener::bind();
    let config = HostConfig {
        id: HostId("unreachable-forge".into()),
        name: "Unreachable".into(),
        address: refusing.address().to_string(),
        fingerprint: pin.clone().into(),
        kind: HostKind::Remote,
    };
    let client = ForgeClient::new(&config.address, &pin, &identity).expect("client");
    test_support::editor::core::connect_client(&mut core, &config, client);
    let chosen: EngineConfig = serde_json::from_value(serde_json::json!({
        "engine": "claude",
        "model": "chosen-model",
        "effort": null,
    }))
    .expect("engine config");
    core.host_mut(&config.id)
        .expect("host")
        .remember_model_config(chosen.clone());

    test_support::wait::wait_until(
        "failed model choice reaches the composer",
        Duration::from_secs(20),
        || {
            core.drain_with(|_, _| {});
            core.host(&config.id)
                .expect("host")
                .preference_failure()
                .is_some()
        },
    );
    let host = core.host(&config.id).expect("host");
    assert_eq!(
        host.pending_harness_config(EngineId::Claude),
        Some(&chosen),
        "the choice disappeared after Forge failed to save it"
    );
    core.host_mut(&config.id).expect("host").retry_preferences();
    assert!(
        core.host(&config.id)
            .expect("host")
            .preference_failure()
            .is_none()
    );
}
