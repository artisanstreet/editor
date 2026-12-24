use artisan_api::{
    ChoiceSemantic, EngineConfig, EngineId, Model, ModelAxis, ModelCustomization,
    ModelCustomizationsError, SpeedLevel, ThinkingLevel, model_customizations,
};
use editor_settings::model_options::{Catalog, Choice, Direction, Edit, EditError, Id};
use std::rc::Rc;

fn agent_model(id: &str, efforts: &[&str]) -> Model {
    Model {
        id: id.into(),
        efforts: efforts.iter().map(|level| (*level).to_owned()).collect(),
        ..Model::default()
    }
}

fn saved(
    edit: &Edit,
    current: &[ModelCustomization],
    name: &str,
    id: &str,
    label: &str,
) -> Vec<ModelCustomization> {
    let patch = edit
        .save(current, name, "", id, label)
        .expect("the valid edit should serialize");
    model_customizations(&patch).expect("the picker should accept the edited settings")
}

#[test]
fn option_picker_matches_the_selected_agent_and_model_and_omits_generated_defaults() {
    let main = agent_model("main", &["low", "high"]);
    let lite = agent_model("lite", &["medium"]);
    let other = agent_model("other", &["max"]);
    let models = [
        (EngineId::Codex, &main),
        (EngineId::Codex, &lite),
        (EngineId::Claude, &other),
    ];
    let mut edit = Edit::add(Rc::from([]));
    edit.choose(Choice::Engine(Some(EngineId::Codex)));
    edit.choose(Choice::Model(Some(Id::Known("main".into()))));
    let choices = Catalog::collect(&edit, models.into_iter());
    assert_eq!(
        choices
            .models()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["lite", "main"]
    );
    assert_eq!(
        choices
            .options()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["high", "low"]
    );
    edit.choose(Choice::Option(Id::Known("high".into())));
    edit.choose(Choice::Engine(Some(EngineId::Claude)));
    assert!(matches!(
        edit.save(&[], "Renamed", "", "", "Full"),
        Err(EditError::Option)
    ));
    let changed = Catalog::collect(&edit, models.into_iter());
    assert!(changed.options().contains_key("max"));
    assert!(!changed.options().contains_key("high"));
}

#[test]
fn a_rule_changes_the_display_and_visibility_without_changing_the_native_binding() {
    let mut edit = Edit::add(Rc::from([]));
    edit.choose(Choice::Engine(Some(EngineId::Codex)));
    edit.choose(Choice::Model(Some(Id::Known("main".into()))));
    edit.choose(Choice::Option(Id::Known("max".into())));
    edit.choose(Choice::Visibility(Some(false)));
    edit.choose(Choice::Meaning(Some(ChoiceSemantic::Intensity(
        ThinkingLevel::ExtraHigh,
    ))));
    let rules = saved(&edit, &[], "Long answers", "wrong", "Deep");
    let model = agent_model("main", &["low", "max"]);
    let config = EngineConfig::new(EngineId::Codex);
    let options = model.specification(config.engine, &rules).visible_choices(
        ModelAxis::Thinking,
        &config,
        true,
    );
    let choice = options
        .iter()
        .find(|choice| choice.label == "Deep")
        .unwrap();
    assert_eq!(choice.apply(&config).effort.as_deref(), Some("max"));
    assert_eq!(
        choice.semantic,
        ChoiceSemantic::Intensity(ThinkingLevel::ExtraHigh)
    );
    let other = agent_model("other", &["low", "max"]);
    assert!(
        !other
            .specification(config.engine, &rules)
            .visible_choices(ModelAxis::Thinking, &config, true)
            .iter()
            .any(|choice| choice.id == "max")
    );
    let mut edited = Edit::open(Rc::from(rules.clone()), 0).unwrap();
    edited.choose(Choice::Visibility(Some(true)));
    let hidden = saved(&edited, &rules, "Long answers", "", "Deep");
    assert!(
        !model
            .specification(config.engine, &hidden)
            .visible_choices(ModelAxis::Thinking, &config, false)
            .iter()
            .any(|choice| choice.id == "max")
    );
    let selected = choice.apply(&config);
    assert!(
        model
            .specification(config.engine, &hidden)
            .visible_choices(ModelAxis::Thinking, &selected, false)
            .iter()
            .any(|choice| choice.id == "max" && choice.hidden)
    );
}

#[test]
fn reordering_and_deleting_by_position_preserves_other_rules_even_with_duplicate_names() {
    let first = saved(&Edit::add(Rc::from([])), &[], "Work", "high", "Quick");
    let next = saved(
        &Edit::add(Rc::from(first.clone())),
        &first,
        "Work",
        "high",
        "Deep",
    );
    let mut edit = Edit::open(Rc::from(next.clone()), 1).unwrap();
    edit.reorder(Direction::Earlier).unwrap();
    assert!(matches!(
        edit.reorder(Direction::Earlier),
        Err(EditError::AtEdge)
    ));
    let moved = saved(&edit, &next, "Work", "", "Long");
    let model = agent_model("main", &["high"]);
    let config = EngineConfig::new(EngineId::Codex);
    let visible = |rules: &[ModelCustomization]| {
        model
            .specification(config.engine, rules)
            .visible_choices(ModelAxis::Thinking, &config, false)
            .into_iter()
            .find(|choice| choice.id == "high")
            .unwrap()
            .label
    };
    assert_eq!(visible(&next), "Deep");
    assert_eq!(visible(&moved), "Quick");
    let last = Edit::open(Rc::from(moved.clone()), 1).unwrap();
    let remaining = model_customizations(&last.delete(&moved).unwrap()).unwrap();
    assert_eq!(visible(&remaining), "Long");
}

#[test]
fn stale_edits_and_deletions_cannot_replace_another_sessions_changes() {
    let original = saved(&Edit::add(Rc::from([])), &[], "Work", "high", "Quick");
    let updating = Edit::open(Rc::from(original.clone()), 0).unwrap();
    let adding = Edit::add(Rc::from(original.clone()));
    let newer = saved(&updating, &original, "Work", "", "Long");
    assert!(matches!(
        updating.save(&newer, "Work", "", "", "Short"),
        Err(EditError::Changed)
    ));
    assert!(matches!(updating.delete(&newer), Err(EditError::Changed)));
    assert!(matches!(
        adding.save(&newer, "Second", "", "low", "Short"),
        Err(EditError::Changed)
    ));
}

#[test]
fn switching_settings_clears_incompatible_mappings_and_the_server_limits_apply_before_save() {
    let mut edit = Edit::add(Rc::from([]));
    edit.choose(Choice::Axis(ModelAxis::Speed));
    edit.choose(Choice::Meaning(Some(ChoiceSemantic::Speed(
        SpeedLevel::Fast,
    ))));
    edit.choose(Choice::Option(Id::Known("priority".into())));
    edit.choose(Choice::Axis(ModelAxis::Context));
    assert!(matches!(
        edit.save(&[], "Larger", "", "", "Long"),
        Err(EditError::Option)
    ));
    let rules = saved(&edit, &[], "Larger", "100000", "Long");
    assert_eq!(rules[0].semantic, None);
    edit.choose(Choice::Meaning(Some(ChoiceSemantic::Speed(
        SpeedLevel::Fast,
    ))));
    assert!(matches!(
        edit.save(&[], "Fast", "", "10000", ""),
        Err(EditError::Invalid(
            ModelCustomizationsError::ExecutionDomain { .. }
        ))
    ));
    edit.choose(Choice::Meaning(None));
    assert!(matches!(
        edit.save(&[], "Fast", "", "10000", &"ø".repeat(129)),
        Err(EditError::Invalid(ModelCustomizationsError::BadName { .. }))
    ));
    assert!(matches!(
        edit.save(&[], "Unused", "", "10000", "  "),
        Err(EditError::Unchanged)
    ));
}

#[test]
fn manual_model_ids_survive_discovery_gaps_and_compaction_windows_keep_their_token_count() {
    let mut edit = Edit::add(Rc::from([]));
    edit.choose(Choice::Engine(Some(EngineId::Claude)));
    edit.choose(Choice::Model(Some(Id::Other)));
    edit.choose(Choice::Axis(ModelAxis::Compaction));
    assert!(matches!(
        edit.save(&[], "Small", "", "32000", ""),
        Err(EditError::Model)
    ));
    assert!(matches!(
        edit.save(&[], "Small", "opus", "0", ""),
        Err(EditError::Compaction)
    ));
    let saved = edit.save(&[], "Small", "  opus ", " 32000 ", "").unwrap();
    let rules = model_customizations(&saved).unwrap();
    let edit = Edit::open(rules.clone().into(), 0).unwrap();
    let patched = edit.save(&rules, "Shorter", "", "", "Early").unwrap();
    let model = Model {
        id: "opus".to_owned(),
        context_window: Some(200_000),
        ..Model::default()
    };
    let config = EngineConfig::new(EngineId::Claude);
    let spec = model.specification(config.engine, &model_customizations(&patched).unwrap());
    let choices = spec.visible_choices(ModelAxis::Compaction, &config, false);
    let applied = choices
        .iter()
        .find(|choice| choice.label == "Early")
        .unwrap()
        .apply(&config);
    assert_eq!(applied.compaction_window_override(), Some(32000));
}
