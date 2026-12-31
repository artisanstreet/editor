use artisan_api::{ContentId, ContentRef, Item, ItemKind, NoticeKind, TextContent};
use editor_aqua::conversation::content::{SourceField, SourceOwners};
use editor_aqua::core::ForgeClient;
use std::sync::Arc;

fn source(digit: char) -> ContentRef {
    ContentRef {
        id: ContentId(digit.to_string().repeat(64)),
        bytes: 10,
        lines: 1,
    }
}

fn notice(reference: ContentRef) -> Item {
    test_support::items::item(
        "notice",
        "thread",
        1,
        ItemKind::Notice {
            kind: NoticeKind::Info,
            text: TextContent::Stored(reference),
        },
    )
}

#[test]
fn source_owner_updates_revision_and_drops_recreated_host() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(dir.path());
    let config = test_support::editor::core::remote_host("source-host");
    let client = ForgeClient::new(
        &config.address,
        &config.fingerprint,
        &core.identities().unwrap().classical,
    )
    .unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client.clone());
    let instance = core.host(&config.id).unwrap().instance();
    let first = notice(source('1'));
    let mut owners = SourceOwners::default();
    assert!(owners.open(&core, &config.id, instance, &first, SourceField::Notice));
    assert_eq!(
        owners
            .get(&first.id, &SourceField::Notice)
            .unwrap()
            .window()
            .source(),
        &source('1')
    );
    let next = Arc::new(notice(source('2')));
    owners.retain(&core, |_| Some(Arc::clone(&next)));
    assert_eq!(
        owners
            .get(&first.id, &SourceField::Notice)
            .unwrap()
            .window()
            .source(),
        &source('2')
    );
    core.remove_host(&config.id).unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    owners.retain(&core, |_| Some(Arc::clone(&next)));
    assert!(owners.get(&first.id, &SourceField::Notice).is_none());
    assert!(!owners.open(&core, &config.id, instance, &next, SourceField::Notice));
}
