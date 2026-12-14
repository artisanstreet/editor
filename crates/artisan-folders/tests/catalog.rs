#[cfg(unix)]
use super::{LookupError, project};
use crate::{Folder, FolderId};
#[cfg(unix)]
use std::collections::HashSet;

fn entry(id: u64, name: &str) -> Folder {
    Folder {
        id: FolderId(id),
        name: name.to_owned(),
        modified: 0,
    }
}

#[cfg(target_os = "macos")]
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

#[cfg(unix)]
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

#[test]
fn a_folder_outside_the_volume_and_an_unlisted_local_child_cannot_be_selected() {
    use super::{Catalog, LookupError};
    let root = std::env::temp_dir().join("Artisan");
    let source = Box::new(|folder| match folder {
        FolderId::ROOT => Ok(vec![entry(1, "Projects")]),
        FolderId(1) => Ok(vec![entry(2, "Sample")]),
        _ => panic!("unexpected request {folder:?}"),
    });
    let mut tree = Catalog::new(source, "Artisan".into());
    let home = tree.initial(&root, &[entry(1, "Projects")]).unwrap();
    assert_eq!(
        tree.select(&root, &home.join("Sample")).unwrap(),
        FolderId(2)
    );
    for outside in [
        root.with_file_name("Artisan Backup"),
        home.join("../elsewhere"),
    ] {
        assert!(matches!(
            tree.select(&root, &outside),
            Err(LookupError::Outside { .. } | LookupError::Component(_))
        ));
    }
    assert!(matches!(
        tree.select(&root, &home.join("unlisted")),
        Err(LookupError::Missing(FolderId(1)))
    ));
}
