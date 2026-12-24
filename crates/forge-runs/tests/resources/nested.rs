use crate::resources::nested::{Nested, find};
use std::path::Path;

fn project(files: &[&str]) -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    for file in files {
        let file = project.path().join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"clip").unwrap();
    }
    project
}

#[test]
fn a_link_reaches_the_one_subfolder_holding_its_whole_path() {
    let project = project(&["guns/audio/previews/a.wav", "music/a.wav"]);
    let expected = Nested::Only(project.path().join("guns/audio/previews/a.wav"));
    for written in ["previews/a.wav", "./previews/a.wav"] {
        assert_eq!(find(project.path(), Path::new(written)), expected);
    }
}

#[test]
fn a_link_matching_several_subfolders_is_not_guessed() {
    let project = project(&["guns/previews/a.wav", "music/previews/a.wav"]);
    assert_eq!(
        find(project.path(), Path::new("previews/a.wav")),
        Nested::Several
    );
}

#[test]
fn copies_in_worktrees_and_dependencies_do_not_compete_with_the_project() {
    let project = project(&[
        "guns/previews/a.wav",
        ".worktrees/fix/guns/previews/a.wav",
        "node_modules/kit/previews/a.wav",
    ]);
    assert_eq!(
        find(project.path(), Path::new("previews/a.wav")),
        Nested::Only(project.path().join("guns/previews/a.wav"))
    );
}

#[test]
fn a_link_climbing_out_of_its_folder_is_not_searched_for() {
    let project = project(&["guns/previews/a.wav"]);
    assert_eq!(
        find(project.path(), Path::new("../previews/a.wav")),
        Nested::Nowhere
    );
}
