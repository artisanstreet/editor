use super::*;
use crate::customise::{Customisation, MaterializeError, materialize};

#[test]
fn an_unreadable_ownership_record_keeps_an_external_edit() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("claude");
    let file = home.join(".claude/CLAUDE.md");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "edited outside Artisan").unwrap();
    fs::create_dir_all(record_path(&home)).unwrap();
    let applied = apply_prompt(EngineId::Claude, &home, "canonical", false);
    assert!(
        matches!(&applied, Some(PromptApplied::Failed(reason)) if reason.contains("global-prompt.sha256")),
        "{applied:?}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "edited outside Artisan");
    assert!(!crate::home::forge_records(&home).join(BACKUPS).exists());
}

#[test]
fn codex_takeover_preserves_both_the_override_and_the_hidden_base() {
    for canonical in ["managed", ""] {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = home.join(".codex");
        fs::create_dir_all(&config).unwrap();
        let base = config.join("AGENTS.md");
        let shadow = config.join("AGENTS.override.md");
        fs::write(&base, "base").unwrap();
        fs::write(&shadow, "override").unwrap();

        assert!(matches!(
            apply_prompt(EngineId::Codex, &home, canonical, false),
            Some(PromptApplied::Synced)
        ));
        let mut recovered = fs::read_dir(crate::home::forge_records(&home).join(BACKUPS))
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect::<Vec<_>>();
        recovered.sort();
        assert_eq!(recovered, ["base", "override"]);
        assert!(!shadow.exists());
        if canonical.is_empty() {
            assert!(!base.exists());
        } else {
            assert_eq!(fs::read_to_string(base).unwrap(), canonical);
        }
    }
}

#[test]
fn a_prompt_that_cannot_be_written_fails_the_launch() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("claude");
    fs::create_dir_all(home.join(".claude/CLAUDE.md")).unwrap();
    let settings = Customisation {
        prompt: Some("Be brief.".to_owned()),
        skills_dir: root.path().join("skills"),
        ..Customisation::default()
    };
    let launched = materialize(EngineId::Claude, &home, settings, std::convert::identity);
    assert!(
        matches!(
            &launched,
            Err(MaterializeError::Prompt {
                engine: EngineId::Claude,
                source,
            }) if matches!(**source, ApplyPromptError::Read { .. })
        ),
        "{launched:?}"
    );
}
