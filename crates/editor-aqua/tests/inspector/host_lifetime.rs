use artisan_api::ThreadId;
use editor_aqua::core::{HostConfig, HostId, HostKind};
use test_support::net::ClosingListener;

fn config(forge: &ClosingListener) -> HostConfig {
    HostConfig {
        id: HostId("same-host".into()),
        name: "Forge".into(),
        address: forge.address().to_string(),
        fingerprint: "0".repeat(64).into(),
        kind: HostKind::Remote,
    }
}

#[test]
fn inspector_scope_rejects_same_id_host_replacement_until_followed() {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    let forge = ClosingListener::bind();
    let config = config(&forge);
    test_support::editor::core::connect(&mut core, &config);
    let mut conversation = editor_aqua::conversation::controller::Conversation::new(&core);
    conversation.open = Some((config.id.clone(), ThreadId("thread".into())));
    let mut inspector = editor_aqua::inspector::Inspector::default();
    assert!(inspector.follow(&core, &conversation));
    assert!(inspector.is_current(&core));
    core.remove_host(&config.id).unwrap();
    test_support::editor::core::connect(&mut core, &config);
    assert!(!inspector.is_current(&core));
    assert!(inspector.follow(&core, &conversation));
    assert!(inspector.is_current(&core));
    core.remove_host(&config.id).unwrap();
    assert!(!inspector.is_current(&core));
}
