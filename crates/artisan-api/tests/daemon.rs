use artisan_api::daemon::{
    Assignment, Availability, Catalog, Choice, HOUR, Initiative, Profile, QuietHours, Role,
};
use artisan_api::{EngineId, EngineStatus, ProjectId, Seat};
use serde_json::json;

fn engine(id: EngineId, used: u8) -> EngineStatus {
    serde_json::from_value(json!({
        "engine": id,
        "install": {"state":"installed", "version": "1"},
        "sign_in": {"state":"signed_in"},
        "models": [{"id":"first", "name":"First"}, {"id":"second","name":"Second","supports_images":true}],
        "usage":{"read_at":1, "windows":[{"label":"Week","used_percent":used,"resets_at":100}]}
    })).expect("a working account")
}

fn pick(engine: EngineId, model: &str) -> Choice {
    Choice {
        engine,
        model: model.into(),
        reasoning: None,
    }
}

#[test]
fn old_project_models_are_ignored_and_shared_fallbacks_cannot_repeat_the_primary() {
    let id = ProjectId::from("editor");
    let value = json!({"name":"Bev","roles":{"drone":{"preferred":{"engine":"claude","model":"first"}}},"projects":{"editor":{"initiative":"cracked","roles":{"drone":{"preferred":{"engine":"codex","model":"second"}}}}}});
    let profile = Profile::read(Some(&value)).expect("valid project override");
    assert_eq!(profile.initiative(&id), Initiative::Cracked);
    assert_eq!(
        profile.initiative(&ProjectId::scratch()),
        Initiative::Passive
    );
    assert_eq!(
        profile.assignment(&id, Role::Drone).preferred,
        Some(pick(EngineId::Claude, "first"))
    );
    let mut invalid = value;
    invalid["roles"]["drone"]["fallbacks"] = json!([{"engine":"claude","model":"first"}]);
    assert!(
        Profile::read(Some(&invalid)).is_err(),
        "a model cannot fall back to itself"
    );
    let quiet = QuietHours {
        start_utc: 22,
        end_utc: 6,
    };
    assert!(
        quiet.contains(23 * HOUR) && quiet.contains(HOUR) && !quiet.contains(6 * HOUR),
        "quiet hours cross midnight"
    );
}

#[test]
fn older_model_choices_share_the_visible_agent_without_mixing_role_instructions() {
    let profile = Profile::read(Some(&json!({"roles":{
        "personal":{"preferred":{"engine":"claude","model":"first"}},
        "project":{"preferred":{"engine":"codex","model":"second"}},
        "summary":{"instructions":"Keep it short."},
        "memory":{"preferred":{"engine":"codex","model":"second"}}
    }})))
    .unwrap();
    let project = ProjectId::from("editor");
    for role in [Role::Personal, Role::Project, Role::Summary] {
        assert_eq!(
            profile.assignment(&project, role).preferred,
            Some(pick(EngineId::Claude, "first"))
        );
    }
    assert_eq!(
        profile.assignment(&project, Role::Stimuli).preferred,
        Some(pick(EngineId::Codex, "second"))
    );
    assert_eq!(
        profile.assignment(&project, Role::Summary).instructions,
        "Keep it short."
    );
    assert!(
        profile
            .assignment(&project, Role::Personal)
            .instructions
            .is_empty()
    );
}

#[test]
fn exhaustion_skips_shared_capacity_and_recovers_at_reset_without_enrolling_suggestions() {
    let full = engine(EngineId::Claude, 100);
    let ready = engine(EngineId::Codex, 0);
    let mut catalog = Catalog {
        engines: vec![&full, &ready],
        resting: &[],
        cooling: &[],
        now: 50,
        reserve: 25,
        images: false,
    };
    let mut assignment = Assignment {
        preferred: Some(pick(EngineId::Claude, "first")),
        ..Assignment::default()
    };
    assert_eq!(
        catalog.choose(&assignment, None),
        Err(Availability::Exhausted)
    );
    assert_eq!(catalog.suggestions(&assignment).len(), 2);
    assignment.fallbacks = vec![
        pick(EngineId::Claude, "second"),
        pick(EngineId::Codex, "second"),
    ];
    assert_eq!(
        catalog
            .choose(&assignment, None)
            .expect("approved fallback")
            .config
            .engine,
        EngineId::Codex
    );
    catalog.now = 100;
    assert_eq!(
        catalog
            .choose(&assignment, None)
            .expect("recovered primary")
            .config
            .engine,
        EngineId::Claude
    );
    catalog.images = true;
    assert_eq!(
        catalog
            .choose(&assignment, None)
            .expect("image-capable fallback")
            .config
            .model
            .as_deref(),
        Some("second")
    );
}

fn catalog(engine: &EngineStatus) -> Catalog<'_> {
    Catalog {
        engines: vec![engine],
        resting: &[],
        cooling: &[],
        now: 50,
        reserve: 20,
        images: false,
    }
}

#[test]
fn a_pooled_account_can_take_over_when_the_main_seat_is_reserved() {
    let mut status = engine(EngineId::Codex, 86);
    let choice = pick(EngineId::Codex, "first");
    assert_eq!(
        catalog(&status).select(&choice),
        Err(Availability::Reserved)
    );
    status.accounts.push(serde_json::from_value(json!({"id":"paid","sign_in":{"state":"signed_in","plan":{"kind":"known","plan":"api_key"}}})).expect("api account"));
    assert!(catalog(&status).select(&choice).unwrap().metered);
    status.accounts[0].sign_in = status.sign_in.clone();
    assert!(
        matches!(
            catalog(&status)
                .select(&choice)
                .expect("enrolled subscription")
                .seat,
            Seat::Pooled { .. }
        ),
        "the primary account must retain its reserve"
    );
}

#[test]
fn a_disconnected_primary_uses_a_configured_api_model_only_after_fallback_is_enabled() {
    let mut preferred = engine(EngineId::Antigravity, 0);
    preferred.sign_in = artisan_api::SignInState::SignedOut;
    preferred.models = [].into();
    let mut fallback = engine(EngineId::Claude, 0);
    fallback.sign_in = serde_json::from_value(
        json!({"state":"signed_in","plan":{"kind":"known","plan":"api_key"}}),
    )
    .expect("paid fallback");
    let mut routes = catalog(&preferred);
    routes.engines.push(&fallback);
    let mut assignment = Assignment {
        preferred: Some(pick(EngineId::Antigravity, "first")),
        ..Assignment::default()
    };
    let sign_in = Availability::SignedOut {
        engine: EngineId::Antigravity,
    };
    assert_eq!(routes.choose(&assignment, None), Err(sign_in));
    assignment.fallbacks.push(pick(EngineId::Claude, "second"));
    let selected = routes.choose(&assignment, None).expect("approved fallback");
    assert_eq!(selected.fallback, Some(sign_in));
    assert_eq!(selected.config.engine, EngineId::Claude);
}

#[test]
fn an_automatic_route_keeps_the_reason_no_connected_model_can_run() {
    let mut status = engine(EngineId::Codex, 100);
    let assignment = Assignment::default();
    assert_eq!(
        catalog(&status).choose(&assignment, None),
        Err(Availability::Exhausted)
    );
    status.usage = None;
    status.sign_in = serde_json::from_value(
        json!({"state":"signed_in","plan":{"kind":"known","plan":"api_key"}}),
    )
    .expect("API key account");
    assert!(catalog(&status).choose(&assignment, None).unwrap().metered);
}

#[test]
fn automatic_routes_consider_compatible_models_and_hide_resting_accounts_from_recommendations() {
    let first = engine(EngineId::Claude, 0);
    let second = engine(EngineId::Codex, 0);
    let assignment = Assignment::default();
    let mut board = artisan_api::daemon::board::Board::default();
    board.rest(EngineId::Claude, "second", Seat::Primary, 30, 60);
    let mut catalog = Catalog {
        engines: vec![&first, &second],
        resting: &board.resting,
        images: true,
        ..catalog(&first)
    };
    let eligible = pick(EngineId::Codex, "second");
    assert_eq!(catalog.primary(&assignment, None), Some(eligible.clone()));
    assert_eq!(catalog.suggestions(&assignment), vec![eligible.clone()]);
    let mut configured = assignment;
    configured.preferred = Some(pick(EngineId::Claude, "second"));
    assert_eq!(
        catalog.choose(&configured, None),
        Err(Availability::CoolingDown)
    );
    configured.fallbacks.push(eligible);
    assert_eq!(
        catalog
            .choose(&configured, None)
            .expect("permitted fallback")
            .config
            .engine,
        EngineId::Codex
    );
    catalog.now = 60;
    assert_eq!(
        catalog
            .choose(&configured, None)
            .expect("preferred model available again")
            .config
            .engine,
        EngineId::Claude
    );
}

#[test]
fn project_quiet_hours_can_override_or_disable_a_shared_schedule_and_resume_inheriting_it() {
    let mut profile = Profile::read(Some(&json!({
        "quiet":{"start_utc":22,"end_utc":8},
        "projects":{
            "editor":{"quiet":"off"},
            "cloud":{"quiet":{"start_utc":10,"end_utc":12}},
            "workshop":{"instructions":"Keep changes local."}
        }
    })))
    .unwrap();
    let editor = ProjectId::from("editor");
    let cloud = ProjectId::from("cloud");
    let workshop = ProjectId::from("workshop");
    assert!(!profile.quiet(&editor, HOUR));
    assert!(profile.quiet(&workshop, HOUR));
    assert!(!profile.quiet(&cloud, HOUR));
    assert!(profile.quiet(&cloud, 11 * HOUR));
    assert_eq!(
        Profile::read(Some(&serde_json::to_value(&profile).unwrap())).unwrap(),
        profile
    );
    let settings = profile.projects.get_mut(&editor).unwrap();
    settings.quiet = None;
    assert!(profile.quiet(&editor, HOUR));
    profile.quiet = None;
    assert!(!profile.quiet(&editor, HOUR));
    assert!(profile.quiet(&cloud, 11 * HOUR));
}

#[test]
fn saved_background_caps_cannot_block_new_stimuli_or_workers() {
    use artisan_api::daemon::board::Board;

    let profile = Profile::read(Some(&json!({
        "name":"Pearl",
        "background_limit": 12,
        "projects":{"editor":{"daily_limit":1,"instructions":"Check the build."}}
    })))
    .unwrap();
    let saved = serde_json::to_value(&profile).unwrap();
    assert_eq!(saved["name"], "Pearl");
    assert_eq!(
        saved["projects"]["editor"]["instructions"],
        "Check the build."
    );
    assert!(saved.get("background_limit").is_none());
    assert!(saved["projects"]["editor"].get("daily_limit").is_none());

    let status = engine(EngineId::Claude, 0);
    let selection = catalog(&status)
        .select(&pick(EngineId::Claude, "first"))
        .unwrap();
    let project = ProjectId::from("editor");
    let mut board = Board::default();
    for _ in 0..7 {
        for role in [Role::Stimuli, Role::Drone] {
            board
                .reserve(
                    &profile,
                    &project,
                    role,
                    HOUR,
                    &artisan_api::RunId::new(),
                    &selection,
                )
                .unwrap();
        }
    }
    assert_eq!(board.ledger.background, 14);
}

#[test]
fn legacy_limits_do_not_block_work_and_usage_stays_scoped_to_its_project_and_day() {
    use artisan_api::daemon::{
        DAY,
        board::{Board, Tokens},
    };
    let status = engine(EngineId::Claude, 0);
    let catalog = Catalog {
        engines: vec![&status],
        resting: &[],
        cooling: &[],
        now: 1,
        reserve: 25,
        images: false,
    };
    let selection = catalog.select(&pick(EngineId::Claude, "first")).unwrap();
    let profile = Profile::read(Some(&json!({
        "roles":{"drone":{"daily_limit":3}},
        "projects":{
            "editor":{"roles":{"drone":{"daily_limit":1}}},
            "forge":{"roles":{"drone":{"daily_limit":5}}}
        }
    })))
    .unwrap();
    let editor = ProjectId::from("editor");
    let forge = ProjectId::from("forge");
    let mut board = Board::default();
    let spend = |board: &mut Board, project: &ProjectId, when| {
        board.reserve(
            &profile,
            project,
            Role::Drone,
            when,
            &artisan_api::RunId::new(),
            &selection,
        )
    };
    spend(&mut board, &forge, HOUR).unwrap();
    spend(&mut board, &editor, HOUR).unwrap();
    spend(&mut board, &editor, HOUR).unwrap();
    spend(&mut board, &forge, HOUR).unwrap();
    spend(&mut board, &forge, HOUR).unwrap();
    let usage = Tokens {
        input: 120,
        cached: 86,
        output: 22,
    };
    board.ledger.record_usage(&editor, Role::Drone, HOUR, usage);
    assert_eq!(
        board.ledger.totals(Some(&editor), Role::Drone).tokens,
        usage
    );
    assert_eq!(
        board.ledger.totals(Some(&forge), Role::Drone).tokens,
        Tokens::default()
    );
    assert_eq!(board.ledger.background, 5);
    spend(&mut board, &editor, DAY).unwrap();
    board.ledger.record_usage(&forge, Role::Drone, HOUR, usage);
    assert_eq!(board.ledger.background, 1);
    assert_eq!(
        board.ledger.totals(None, Role::Drone).tokens,
        Tokens::default()
    );
    assert_eq!(board.ledger.totals(Some(&forge), Role::Drone).requests, 0);
}

#[test]
fn an_exhausted_antigravity_group_does_not_block_a_gemini_fallback() {
    let status: EngineStatus = serde_json::from_value(json!({
        "engine": EngineId::Antigravity,
        "install": {"state": "installed", "version": "1"},
        "sign_in": {"state": "signed_in"},
        "models": [
            {"id": "gemini-pro-orchestrator-neon", "name": "Orchestrator (Neon)"},
            {"id": "claude-sonnet-5-5-low", "name": "Claude Sonnet 5.5 (Low)"},
            {"id": "gpt-oss-120b-medium", "name": "GPT-OSS 120B (Medium)"}
        ],
        "usage": {"read_at": 1, "windows": [
            {"label": "Weekly", "scope": "Gemini Models", "used_percent": 25, "resets_at": 100},
            {"label": "5 hours", "scope": "Claude and GPT models", "used_percent": 100, "resets_at": 120}
        ]}
    })).unwrap();
    let routes = catalog(&status);
    let gemini = pick(EngineId::Antigravity, "gemini-pro-orchestrator-neon");
    let assignment = Assignment {
        preferred: Some(pick(EngineId::Antigravity, "claude-sonnet-5-5-low")),
        fallbacks: vec![
            pick(EngineId::Antigravity, "gpt-oss-120b-medium"),
            gemini.clone(),
        ],
        ..Assignment::default()
    };
    let selection = routes.choose(&assignment, None).unwrap();
    assert_eq!(selection.fallback, Some(Availability::Exhausted));
    assert_eq!(selection.config.model, Some(gemini.model));
    assert_eq!(
        selection.limit.unwrap().scope.as_deref(),
        Some("Gemini Models")
    );
}

#[test]
fn an_exhausted_opencode_go_account_uses_the_first_configured_alternative() {
    let status:EngineStatus=serde_json::from_value(json!({
        "engine":"opencode",
        "install":{"state":"installed","version":"1"},
        "sign_in":{"state":"signed_in"},
        "models":[{"id":"opencode-go/first","name":"First"},{"id":"ollama/local","name":"Local"},{"id":"custom/cloud-free","name":"Custom"}],
        "usage":{"read_at":1,"windows":[{"label":"Week","scope":"OpenCode Go","used_percent":100,"resets_at":100}]}
    })).unwrap();
    let catalog = catalog(&status);
    let cloud = pick(EngineId::OpenCode, "opencode-go/first");
    let local = pick(EngineId::OpenCode, "ollama/local");
    let other = pick(EngineId::OpenCode, "custom/cloud-free");
    let assignment = Assignment {
        preferred: Some(cloud.clone()),
        fallbacks: vec![local.clone(), other.clone()],
        ..Assignment::default()
    };
    assert_eq!(catalog.select(&cloud), Err(Availability::Exhausted));
    let selection = catalog
        .choose(&assignment, None)
        .expect("a local model has a separate allowance");
    assert!(!selection.metered);
    assert_eq!(
        selection.config.model.as_deref(),
        Some(local.model.as_str())
    );
    assert!(selection.limit.is_none());
    assert!(catalog.select(&other).unwrap().metered);
    let mut board = artisan_api::daemon::board::Board::default();
    board.rest(EngineId::OpenCode, &cloud.model, Seat::Primary, 50, 200);
    let after_reset = Catalog {
        now: 101,
        resting: &board.resting,
        ..catalog
    };
    assert_eq!(after_reset.select(&cloud), Err(Availability::CoolingDown));
    assert_eq!(after_reset.select(&local).unwrap().config, selection.config);
}

#[test]
fn model_specific_usage_is_evaluated_and_reported_against_the_same_window() {
    let status: EngineStatus = serde_json::from_value(json!({
        "engine":"claude",
        "install":{"state":"installed","version":"1"},
        "sign_in":{"state":"signed_in"},
        "models":[{"id":"opus","name":"Opus"},{"id":"haiku","name":"Haiku"}],
        "usage":{"read_at":1,"windows":[
            {"label":"Week","used_percent":30,"resets_at":200},
            {"label":"Session","used_percent":95,"resets_at":40},
            {"label":"Week (Opus)","scope":"Opus","used_percent":89,"resets_at":100}
        ]}
    }))
    .unwrap();
    let mut catalog = catalog(&status);
    let opus = pick(EngineId::Claude, "opus");
    let haiku = pick(EngineId::Claude, "haiku");
    assert_eq!(catalog.select(&opus), Err(Availability::Reserved));
    let selection = catalog.select(&haiku).unwrap();
    let limit = selection.limit.unwrap();
    assert_eq!(limit.label, "Week");
    assert_eq!(limit.resets_at, Some(200));
    catalog.reserve = 0;
    assert_eq!(
        catalog.select(&opus).unwrap().limit.unwrap().resets_at,
        Some(100)
    );
    catalog.now = 100;
    assert_eq!(
        catalog.select(&opus).unwrap().limit.unwrap().resets_at,
        Some(200)
    );
}

#[test]
fn editing_pearl_colors_preserves_rgb_channels_and_rejects_partial_input() {
    use artisan_api::daemon::Pearl;
    let colors = " #94faef  6660f6 ".parse::<Pearl>().unwrap();
    assert_eq!(colors.to_string(), "#94FAEF #6660F6");
    for invalid in [
        "112233",
        "#fff #202020",
        "112233 33445566",
        "zz0033 774411",
        "112233 445566 778899",
    ] {
        invalid.parse::<Pearl>().expect_err(invalid);
    }
}

#[test]
fn profiles_from_before_avatar_studio_keep_their_icon_when_edited() {
    use artisan_api::daemon::{Avatar, Finish};
    let mut profile: Profile =
        serde_json::from_value(json!({"avatar":"moon","name":"Bev"})).unwrap();
    assert_eq!(profile.avatar, Avatar::Moon);
    profile.appearance.finish = Finish::PurpleGold;
    let restored: Profile =
        serde_json::from_value(serde_json::to_value(&profile).unwrap()).unwrap();
    assert_eq!(restored, profile);
}
