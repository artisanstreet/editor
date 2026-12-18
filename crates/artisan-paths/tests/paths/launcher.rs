use super::*;

#[test]
fn only_an_app_made_for_the_installed_editor_counts_as_its_launcher() {
    let root = tempfile::tempdir().unwrap();
    let bundle = root.path().join(BUNDLE);
    let editor = root.path().join("installed");
    let program = program(&bundle);
    let record = record(&bundle);
    assert!(!starts(&bundle, &editor).unwrap());
    for file in [&program, &record] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    }
    std::fs::write(&program, "downloaded installer").unwrap();
    assert!(!starts(&bundle, &editor).unwrap());
    std::fs::write(&record, "/another/editor").unwrap();
    assert!(!starts(&bundle, &editor).unwrap());
    std::fs::write(&record, editor.as_os_str().as_encoded_bytes()).unwrap();
    assert!(starts(&bundle, &editor).unwrap());
    std::fs::remove_file(&program).unwrap();
    assert!(!starts(&bundle, &editor).unwrap());
    std::os::unix::fs::symlink(root.path().join("other"), &program).unwrap();
    assert!(!starts(&bundle, &editor).unwrap());
    std::fs::remove_file(&program).unwrap();
    std::os::unix::fs::symlink(&editor, &program).unwrap();
    assert!(starts(&bundle, &editor).unwrap());
}
