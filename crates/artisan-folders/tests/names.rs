use artisan_folders::{
    Folder,
    names::{self, ProjectError},
};
use std::collections::HashSet;

fn folder(index: usize, name: &str) -> Folder {
    serde_json::from_value(serde_json::json!({"id": index, "name": name, "modified": 0}))
        .expect("valid directory entry")
}

#[test]
fn case_collisions_devices_and_invalid_characters_stay_distinct_in_explorer() {
    let long = "😀".repeat(140);
    let raw = [
        "Editor",
        "editor",
        "EDITOR [2]",
        "NUL",
        "_NUL",
        "lpt².log",
        "x:y.",
        "x?y ",
        r"..\outside",
        "..",
        ".",
        &long,
    ];
    let children: Vec<_> = raw
        .iter()
        .enumerate()
        .map(|(index, name)| folder(index + 1, name))
        .collect();
    let ids = children.iter().map(|child| child.id).collect::<Vec<_>>();
    let projected = names::windows(children).expect("map names for Windows");
    assert_eq!(
        projected.len(),
        ids.len(),
        "every remote child needs a Windows alias"
    );
    let mut unique = HashSet::new();
    for (i, child) in projected.iter().enumerate() {
        assert_eq!(
            child.id, ids[i],
            "the remote identity must survive display changes"
        );
        assert!(
            unique.insert(child.name.to_uppercase()),
            "duplicate Windows alias {}",
            child.name
        );
        assert!(
            !child.name.is_empty()
                && !child.name.ends_with(['.', ' '])
                && !child.name.contains([':', '\\', '/', '?'])
                && child.name.encode_utf16().count() <= 255,
            "not a Windows file name: {}",
            child.name
        );
    }
    assert!(
        !unique.contains("NUL") && !unique.contains("LPT².LOG"),
        "reserved devices cannot be folder names"
    );
}

#[test]
fn conflicting_destinations_do_not_turn_into_selectable_items() {
    let result = names::windows(vec![folder(1, "project"), folder(1, "other")]);
    assert!(
        matches!(result, Err(ProjectError::Duplicate(_))),
        "two project names for one identity would pick the wrong folder"
    );
    assert!(
        names::windows(vec![folder(0, "child")]).is_err(),
        "a child cannot shadow the root"
    );
}
