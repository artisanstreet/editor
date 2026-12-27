use super::*;

#[test]
fn inspecting_prompt_line_endings_preserves_edits_inside_the_text() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join(".claude/CLAUDE.md");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let text = "\u{2003}First\r\nSecond\rThird\r\n";
    fs::write(&file, text).unwrap();
    assert_eq!(
        inspect_prompt(EngineId::Claude, home.path(), "First\nSecond\rThird"),
        Some(PromptApplied::Synced)
    );
    assert_eq!(
        inspect_prompt(EngineId::Claude, home.path(), "First\nSecond\nThird"),
        Some(PromptApplied::Drifted(text.to_owned()))
    );
}

#[test]
fn readonly_inspection_never_creates_or_reconciles_prompt_files() {
    let home = tempfile::tempdir().unwrap();
    assert!(matches!(
        inspect_prompt(EngineId::Claude, home.path(), ""),
        Some(PromptApplied::Synced)
    ));
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    let file = home.path().join(".claude/CLAUDE.md");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "external prompt").unwrap();
    assert!(
        matches!(inspect_prompt(EngineId::Claude, home.path(), "canonical"), Some(PromptApplied::Drifted(text)) if text == "external prompt")
    );
    assert_eq!(fs::read_to_string(file).unwrap(), "external prompt");
    assert!(!home.path().join(".artisan").exists());
}
