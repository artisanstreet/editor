use super::*;

#[test]
fn only_the_startup_entry_that_runs_this_forge_is_ours() {
    let forge = Path::new("/home/a/.local/share/artisan-street/forge/forge");
    let entry = entry_text(forge, Path::new("/home/a/.local/state/forge.log"));

    assert!(entry_runs(&entry, forge));
    assert!(!entry_runs(&entry, Path::new("/opt/other/forge")));
    assert!(!entry_runs(
        "[Desktop Entry]\nExec=\"/home/a/.local/share/artisan-street/forge/forge-helper\" --log x\n",
        forge
    ));
}

#[test]
fn a_folder_name_the_desktop_would_expand_is_passed_to_forge_unchanged() {
    let forge = Path::new(r#"/home/a/my "$HOME" 100% `forge`\bin/forge"#);
    let entry = entry_text(forge, Path::new("/tmp/forge.log"));

    assert!(
        entry.contains(
            r#"Exec="/home/a/my \\"\\$HOME\\" 100%% \\`forge\\`\\\\bin/forge" --log "/tmp/forge.log""#
        ),
        "{entry}"
    );
    assert!(entry_runs(&entry, forge));
}
