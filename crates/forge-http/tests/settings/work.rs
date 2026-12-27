use super::{HeldSetting, Incoming, Item, Standing, subjects};
use serde_json::json;
use std::collections::BTreeMap;

#[test]
fn sync_pairs_each_edit_and_removal_with_only_its_own_saved_revision() {
    let held = [("a", 1), ("c", 2), ("d", 3), ("e", 4)]
        .into_iter()
        .map(|(key, revision)| {
            (
                key.to_owned(),
                HeldSetting {
                    revision,
                    standing: Standing::Removed,
                },
            )
        })
        .collect();
    let incoming = [("b", 5), ("c", 6), ("e", 7)]
        .into_iter()
        .map(|(key, revision)| {
            (
                key.to_owned(),
                Incoming {
                    revision,
                    entry: None,
                },
            )
        })
        .collect();
    let prompt = json!("instructions");
    let engine = json!("engine");
    let groups = json!({"large": true});
    let grouped = Item::ModelGroups {
        engine: "claude".into(),
    };
    let local = BTreeMap::from([
        ("c".to_owned(), (&Item::Prompt, &prompt)),
        ("d".to_owned(), (&Item::DefaultEngine, &engine)),
        ("f".to_owned(), (&grouped, &groups)),
    ]);
    let paired = subjects(&held, incoming, local)
        .map(|subject| {
            (
                subject.key,
                subject.held.map(|held| held.revision),
                subject.incoming.map(|change| change.revision),
                subject.local.map(|(_, value)| value),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        paired,
        [
            ("a".to_owned(), Some(1), None, None),
            ("b".to_owned(), None, Some(5), None),
            ("c".to_owned(), Some(2), Some(6), Some(&prompt)),
            ("d".to_owned(), Some(3), None, Some(&engine)),
            ("e".to_owned(), Some(4), Some(7), None),
            ("f".to_owned(), None, None, Some(&groups)),
        ]
    );
}
