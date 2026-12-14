use super::{LookupError, project};
use crate::{Folder, FolderId};
use std::collections::HashSet;

fn entry(id: u64, name: &str) -> Folder {
    Folder {
        id: FolderId(id),
        name: name.to_owned(),
        modified: 0,
    }
}

#[test]
fn distinct_names_survive_unicode_normalization_and_the_volume_length_limit() {
    let mut children = [
        entry(1, "Cafe\u{301}"),
        entry(2, "Café"),
        entry(3, "A:B"),
        entry(4, "A_B"),
        entry(5, &"🧶".repeat(80)),
        entry(6, &"🧶".repeat(79)),
    ];
    project(
        &mut children,
        FolderId::ROOT,
        &HashSet::from([FolderId::ROOT]),
    )
    .unwrap();
    let mut seen = HashSet::new();
    for child in children {
        assert!(
            child.name.len() <= 255 && !child.name.contains(':') && seen.insert(child.name),
            "all identities must have a distinct, usable Mac folder name"
        );
    }
}

#[test]
fn a_listing_cannot_reuse_an_existing_identity_or_escape_its_parent() {
    let known = HashSet::from([FolderId::ROOT, FolderId(1)]);
    for mut listing in [
        vec![entry(1, "parent")],
        vec![entry(2, "alpha"), entry(2, "beta")],
        vec![entry(2, "../other")],
        vec![entry(2, "..")],
    ] {
        assert!(
            matches!(
                project(&mut listing, FolderId(1), &known),
                Err(LookupError::Invalid(FolderId(1)))
            ),
            "ambiguous or non-child entries must be rejected"
        );
    }
}
