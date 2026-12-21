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
fn overrides_follow_one_identity_and_reject_ambiguous_routes() {
    let id = ProjectId::from("editor");
    let value = json!({"name":"Bev","projects":{"editor":{"initiative":"cracked","roles":{"drone":{"preferred":{"engine":"claude","model":"first"}}}}}});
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
    invalid["projects"]["editor"]["roles"]["drone"]["fallbacks"] =
        json!([{"engine":"claude","model":"first"}]);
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
fn exhaustion_skips_shared_capacity_and_recovers_at_reset_without_enrolling_suggestions() {
    let full = engine(EngineId::Claude, 100);
    let ready = engine(EngineId::Codex, 0);
    let mut catalog = Catalog {
        engines: vec![&full, &ready],
        now: 50,
        reserve: 25,
        images: false,
        metered: false,
    };
    let mut assignment = Assignment {
        preferred: Some(pick(EngineId::Claude, "first")),
        ..Assignment::default()
    };
    assert_eq!(
        catalog.choose(&assignment, None, |_| false),
        Err(Availability::Exhausted)
    );
    assert_eq!(catalog.suggestions(&assignment).len(), 2);
    assignment.fallbacks = vec![
        pick(EngineId::Claude, "second"),
        pick(EngineId::Codex, "second"),
    ];
    assert_eq!(
        catalog
            .choose(&assignment, None, |_| false)
            .expect("approved fallback")
            .config
            .engine,
        EngineId::Codex
    );
    catalog.now = 100;
    assert_eq!(
        catalog
            .choose(&assignment, None, |_| false)
            .expect("recovered primary")
            .config
            .engine,
        EngineId::Claude
    );
    catalog.images = true;
    assert_eq!(
        catalog
            .choose(&assignment, None, |_| false)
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
        now: 50,
        reserve: 20,
        images: false,
        metered: false,
    }
}

#[test]
fn a_pooled_account_can_take_over_but_background_capacity_and_api_keys_are_protected() {
    let mut status = engine(EngineId::Codex, 86);
    let choice = pick(EngineId::Codex, "first");
    assert_eq!(
        catalog(&status).select(&choice),
        Err(Availability::Reserved)
    );
    status.accounts.push(serde_json::from_value(json!({"id":"paid","sign_in":{"state":"signed_in","plan":{"kind":"known","plan":"api_key"}}})).expect("api account"));
    assert_eq!(catalog(&status).select(&choice), Err(Availability::Metered));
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
