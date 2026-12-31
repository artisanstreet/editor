use super::*;

fn engine(
    harness: &str,
    install: &serde_json::Value,
    models: &[(&str, &str, &[&str])],
) -> EngineStatus {
    let models: Vec<_> = models
        .iter()
        .map(|(id, name, efforts)| serde_json::json!({"id": id, "name": name, "efforts": efforts}))
        .collect();
    serde_json::from_value(serde_json::json!({
        "engine": harness,
        "install": install,
        "sign_in": {"state": "unknown"},
        "default_model": models.first().map(|model| model["id"].clone()),
        "models": models,
    }))
    .unwrap()
}

fn engines() -> Vec<EngineStatus> {
    let installed = || serde_json::json!({"state": "installed", "version": "1"});
    vec![
        engine(
            "claude",
            &installed(),
            &[
                ("opus", "Claude Opus", &["low", "high"]),
                ("haiku", "Claude Haiku", &[]),
            ],
        ),
        engine(
            "opencode",
            &installed(),
            &[("zen/opus", "Claude Opus", &[]), ("zen/kimi", "Kimi", &[])],
        ),
        engine(
            "codex",
            &serde_json::json!({"state": "absent"}),
            &[("gpt", "GPT", &[])],
        ),
    ]
}

fn saved() -> Saved {
    let mut usual = EngineConfig::new(EngineId::OpenCode);
    usual.model = Some("zen/kimi".to_owned());
    let mut claude = EngineConfig::new(EngineId::Claude);
    claude.model = Some("opus".to_owned());
    claude.effort = Some("high".to_owned());
    Saved {
        default: Some(usual),
        by_harness: [("claude".to_owned(), claude)].into(),
    }
}

fn chosen(
    harness: Option<EngineId>,
    model: Option<&str>,
    effort: Option<&str>,
    saved: &Saved,
) -> Result<(EngineId, Option<String>, Option<String>), String> {
    choose(
        Wanted {
            harness,
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        },
        saved,
        &engines(),
    )
    .map(|config| (config.engine, config.model, config.effort))
    .map_err(|refused| refused.to_string())
}

fn on(
    engine: EngineId,
    model: &str,
    effort: Option<&str>,
) -> (EngineId, Option<String>, Option<String>) {
    (engine, Some(model.to_owned()), effort.map(str::to_owned))
}

#[test]
fn a_task_without_a_choice_runs_the_way_the_user_last_set_up() {
    assert_eq!(
        chosen(None, None, None, &saved()),
        Ok(on(EngineId::OpenCode, "zen/kimi", None))
    );
    assert_eq!(
        chosen(None, None, None, &Saved::default()),
        Ok(on(EngineId::Claude, "opus", None))
    );
}

#[test]
fn naming_a_harness_or_its_saved_model_keeps_the_saved_effort() {
    let kept = Ok(on(EngineId::Claude, "opus", Some("high")));
    assert_eq!(chosen(Some(EngineId::Claude), None, None, &saved()), kept);
    assert_eq!(
        chosen(Some(EngineId::Claude), Some("opus"), None, &saved()),
        kept
    );
    assert_eq!(
        chosen(Some(EngineId::Claude), Some("haiku"), None, &saved()),
        Ok(on(EngineId::Claude, "haiku", None))
    );
}

#[test]
fn a_model_several_harnesses_offer_goes_to_the_usual_one() {
    assert_eq!(
        chosen(None, Some("claude opus"), None, &saved()),
        Ok(on(EngineId::OpenCode, "zen/opus", None))
    );
    assert_eq!(
        chosen(None, Some("Claude Haiku"), None, &saved()),
        Ok(on(EngineId::Claude, "haiku", None))
    );
}

#[test]
fn choices_the_computer_cannot_run_are_refused_with_what_it_can() {
    let claude = Some(EngineId::Claude);
    for (harness, model, effort, expected) in [
        (Some(EngineId::Codex), None, None, "isn't installed"),
        (None, Some("gpt"), None, "list_models"),
        (claude, Some("kimi"), None, "list_models"),
        (claude, Some("opus"), Some("max"), "low, high"),
        (claude, Some("haiku"), Some("low"), "no effort setting"),
    ] {
        let refused = chosen(harness, model, effort, &saved()).unwrap_err();
        assert!(refused.contains(expected), "{refused}");
    }
}
