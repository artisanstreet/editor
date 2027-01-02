use super::*;

#[test]
fn an_updated_editor_replaces_the_app_with_a_sealed_copy_macos_can_identify() {
    let root = tempfile::tempdir().unwrap();
    let bundle = root.path().join(launcher::BUNDLE);
    let editor = root.path().join("installed");
    std::fs::create_dir_all(launcher::program(&bundle).parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&editor, launcher::program(&bundle)).unwrap();
    for (turn, program) in ["/bin/echo", "/bin/cat"].into_iter().enumerate() {
        std::fs::copy(program, &editor).unwrap();
        let fresh = root.path().join(format!("fresh-{turn}.app"));
        assemble(&fresh, &editor, "1.2.3").unwrap();
        swap_in(&fresh, &bundle, &root.path().join(format!("aside-{turn}"))).unwrap();
        assert!(launcher::starts(&bundle, &editor).unwrap());
        let described = std::process::Command::new("/usr/bin/codesign")
            .args(["--display", "--verbose=2"])
            .arg(&bundle)
            .output()
            .unwrap();
        let described = String::from_utf8(described.stderr).unwrap();
        assert!(
            described.contains("Identifier=com.artisanstreet.editor"),
            "{described}"
        );
        assert!(!described.contains("Sealed Resources=none"), "{described}");
    }
    let output = std::process::Command::new(launcher::program(&bundle))
        .arg(launcher::record(&bundle))
        .output()
        .unwrap();
    assert_eq!(output.stdout, editor.as_os_str().as_encoded_bytes());
}

#[test]
fn files_shipped_beside_the_editor_end_up_sealed_inside_the_app() {
    let root = tempfile::tempdir().unwrap();
    let editor = root.path().join("artisan-editor");
    std::fs::copy("/bin/echo", &editor).unwrap();
    let shipped = root.path().join("shipped/Resources/fonts");
    std::fs::create_dir_all(&shipped).unwrap();
    std::fs::write(shipped.join("one.ttf"), "letters").unwrap();
    sys::run(
        "/usr/bin/tar",
        &[
            "-cf",
            &root.path().join(release::EDITOR_CONTENTS).to_string_lossy(),
            "-C",
            &root.path().join("shipped").to_string_lossy(),
            "Resources",
        ],
    )
    .unwrap();
    let bundle = root.path().join(launcher::BUNDLE);
    assemble(&bundle, &editor, "1.2.3").unwrap();
    let inside = bundle.join("Contents/Resources/fonts/one.ttf");
    assert_eq!(std::fs::read_to_string(&inside).unwrap(), "letters");
    std::fs::write(&inside, "changed").unwrap();
    assert!(
        sys::run(
            "/usr/bin/codesign",
            &["--verify", "--strict", &bundle.to_string_lossy()],
        )
        .is_err()
    );
}
