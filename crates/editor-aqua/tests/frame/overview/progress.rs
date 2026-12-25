use artisan_api::{Collection, InspectorWorkflow};
use editor_aqua::frame::overview::progress::{Depth, Mark, sections};

fn workflow(value: serde_json::Value) -> InspectorWorkflow {
    serde_json::from_value(value).expect("an inspector workflow")
}

fn outline(workflow: &InspectorWorkflow) -> Vec<(String, Mark, Depth)> {
    let sections = sections(None, &Collection::default(), std::slice::from_ref(workflow));
    let [section] = sections.as_slice() else {
        panic!("one workflow gives one section: {sections:?}");
    };
    section
        .steps
        .iter()
        .map(|step| (step.text.clone(), step.mark, step.depth))
        .collect()
}

#[test]
fn only_phases_still_running_or_failed_list_their_agents() {
    let swarm = workflow(serde_json::json!({
        "id": "wf",
        "name": "swarm",
        "status": "running",
        "progress": {
            "phases": [
                {"title": "API", "agents": [{"label": "impl:api", "state": "done"}]},
                {"title": "Implement", "agents": [
                    {"label": "impl:metal", "state": "running"},
                    {"label": "impl:web", "state": "done"},
                    {"label": "impl:ime", "state": "queued"},
                ]},
                {"title": "Probe", "agents": [
                    {"label": "probe:a", "state": "done"},
                    {"label": "probe:b", "state": "failed"},
                ]},
                {"title": "Skipped", "agents": [{"label": "skip", "state": "cancelled"}]},
                {"title": "Review"},
            ],
            "unphased": [{"label": "loose", "state": "running"}],
        },
    }));
    let step = |text: &str, mark, depth| (text.to_owned(), mark, depth);
    assert_eq!(
        outline(&swarm),
        vec![
            step("API", Mark::Done, Depth::Step),
            step("Implement", Mark::Active, Depth::Step),
            step("impl:metal", Mark::Active, Depth::Nested),
            step("impl:web", Mark::Done, Depth::Nested),
            step("impl:ime", Mark::Pending, Depth::Nested),
            step("Probe", Mark::Failed, Depth::Step),
            step("probe:a", Mark::Done, Depth::Nested),
            step("probe:b", Mark::Failed, Depth::Nested),
            step("Skipped", Mark::Cancelled, Depth::Step),
            step("Review", Mark::Pending, Depth::Step),
            step("loose", Mark::Active, Depth::Step),
        ]
    );
}

#[test]
fn a_workflow_without_progress_yet_shows_it_is_starting_under_its_name() {
    let starting = workflow(serde_json::json!({"id": "wf", "status": "running"}));
    let all = sections(
        None,
        &Collection::default(),
        std::slice::from_ref(&starting),
    );
    assert_eq!(all[0].title, "Workflow");
    assert_eq!(
        outline(&starting),
        vec![("Starting".to_owned(), Mark::Active, Depth::Step)]
    );
}

#[test]
fn sections_come_in_goal_checklist_workflow_order_and_an_empty_checklist_has_none() {
    let goal = artisan_api::ThreadGoal {
        objective: artisan_api::TextContent::Inline("Ship it\nwith tests".into()),
        summary: "\nShip it".into(),
        state: artisan_api::ThreadGoalState::UsageLimited,
    };
    let plan: Collection<artisan_api::PlanStep> =
        serde_json::from_value(serde_json::json!([{"text": "Write", "status": "pending"}]))
            .expect("a checklist");
    let flow = workflow(serde_json::json!({"id": "wf", "name": "flow", "status": "running"}));
    let titles = |plan: &Collection<artisan_api::PlanStep>| {
        sections(Some(&goal), plan, std::slice::from_ref(&flow))
            .into_iter()
            .map(|section| section.title)
            .collect::<Vec<_>>()
    };
    assert_eq!(titles(&plan), ["Goal", "Checklist", "flow"]);
    assert_eq!(titles(&Collection::default()), ["Goal", "flow"]);
    let all = sections(Some(&goal), &plan, &[]);
    let step = &all[0].steps[0];
    assert_eq!(
        (step.text.as_str(), step.mark),
        ("Ship it", Mark::Plain),
        "the goal is one plain line: its first summary line, whatever its state"
    );
    assert_eq!(
        step.hint
            .as_ref()
            .map(|hint| (hint.title.as_str(), hint.text.as_str())),
        Some(("Goal waiting for usage", "Ship it\nwith tests")),
        "the hover names the goal's state and shows the whole objective"
    );
}
