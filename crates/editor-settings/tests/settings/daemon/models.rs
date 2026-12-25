use artisan_api::{
    EngineId, ProjectId,
    daemon::{Assignment, Choice, Profile, Role},
};
use editor_settings::daemon::models::{Agent, Edit};

fn choice(engine: EngineId, effort: &str) -> Choice {
    Choice {
        engine,
        model: "shared-id".into(),
        reasoning: Some(effort.into()),
    }
}

#[test]
fn fallback_changes_are_scoped_to_one_agent_and_survive_a_restart() {
    let mut profile = Profile::default();
    let id = ProjectId::from("editor");
    let primary = choice(EngineId::Codex, "medium");
    let backup = choice(EngineId::Claude, "high");
    Agent::Assistant.update(
        &mut profile,
        Assignment::default(),
        Edit::Primary(primary.clone()),
    );
    let original = profile.assignment(&id, Role::Personal);
    assert!(original.fallbacks.is_empty());
    Agent::Assistant.update(&mut profile, original, Edit::Fallback(backup.clone()));
    let mut profile = Profile::read(Some(&serde_json::to_value(profile).unwrap())).unwrap();
    for role in [Role::Personal, Role::Project, Role::Summary] {
        let saved = profile.assignment(&id, role);
        assert_eq!(saved.preferred.as_ref(), Some(&primary));
        assert_eq!(saved.fallbacks, std::slice::from_ref(&backup));
    }
    for role in [Role::Drone, Role::Stimuli, Role::Memory] {
        assert!(profile.assignment(&id, role).fallbacks.is_empty());
    }
    let saved = profile.assignment(&id, Role::Personal);
    Agent::Assistant.update(&mut profile, saved, Edit::Fallback(backup));
    assert!(profile.assignment(&id, Role::Project).fallbacks.is_empty());
    assert_eq!(
        profile.assignment(&id, Role::Personal).preferred,
        Some(primary)
    );
}

#[test]
fn tuning_an_alternative_keeps_the_primary_and_promoting_it_prevents_self_fallback() {
    let mut profile = Profile::default();
    let id = ProjectId::scratch();
    let primary = choice(EngineId::Codex, "medium");
    let backup = choice(EngineId::Claude, "high");
    let tuned = choice(EngineId::Claude, "low");
    let mut saved = Assignment {
        preferred: Some(primary.clone()),
        ..Assignment::default()
    };
    for edit in [Edit::Fallback(backup), Edit::Tune(tuned.clone())] {
        Agent::Stimuli.update(&mut profile, saved, edit);
        saved = profile.assignment(&id, Role::Stimuli);
    }
    assert_eq!(saved.preferred, Some(primary));
    assert_eq!(saved.fallbacks, std::slice::from_ref(&tuned));
    Agent::Stimuli.update(&mut profile, saved, Edit::Primary(tuned.clone()));
    let memory = profile.assignment(&id, Role::Memory);
    assert_eq!(memory.preferred, Some(tuned));
    assert!(memory.fallbacks.is_empty());
    profile.validate().unwrap();
}
