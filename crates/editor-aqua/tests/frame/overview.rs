use editor_aqua::frame::overview::{
    AGENTS_EDGE_BOTTOM, AGENTS_EDGE_TOP, AGENTS_KEY, BackgroundShell, Overview, OverviewPanel,
    ShellKind, Subagent, agents_edge_color, background_shells, card,
};
use editor_aqua::inspector::{AgentTarget, InspectorAction, agent_card};
use editor_aqua::ui::scroll_edge::{EdgePaint, EdgeSurface, ScrollEdges};
use editor_aqua::ui::theme::ArtisanTheme;
use std::rc::Rc;
use std::time::Instant;
use test_support::editor::ui::node_with_key;

fn overview_of(count: usize) -> Overview {
    let agents = (0..count)
        .map(|index| {
            let agent: artisan_api::InspectorAgent = serde_json::from_value(serde_json::json!({
                "id": format!("agent-{index}"),
                "label": format!("Agent {index}"),
                "description": format!("Task {index}"),
                "status": "running",
            }))
            .expect("an inspector agent");
            Subagent {
                id: agent.id.clone(),
                target: AgentTarget::of(&agent),
                label: agent.label.clone(),
                task: format!("Task {index}"),
                status: agent.status,
                engine: None,
                card: agent_card(&agent, None),
            }
        })
        .collect();
    Overview {
        project: Some("editor".into()),
        machine: Some("DESKTOP".into()),
        branch: Some("master".into()),
        context: None,
        goal: None,
        plan: artisan_api::Collection::default(),
        workflows: Vec::new(),
        agents,
        shells: Vec::new(),
    }
}

fn mounted_card(overview: &Overview, edges: &ScrollEdges, width: f32, height: f32) -> aqua::UiApp {
    let emit: Rc<dyn Fn(InspectorAction)> = Rc::new(|_| {});
    mounted_card_emitting(overview, edges, width, height, &emit)
}

fn mounted_card_emitting(
    overview: &Overview,
    edges: &ScrollEdges,
    width: f32,
    height: f32,
    emit: &Rc<dyn Fn(InspectorAction)>,
) -> aqua::UiApp {
    let element = card(
        &ArtisanTheme::resolved(),
        overview,
        true,
        emit,
        &OverviewPanel::in_window(height, 1.0, edges),
    )
    .expect("the overview shows");
    test_support::editor::ui::mounted(
        width,
        height,
        aqua_ui::element::Container::column()
            .width(width)
            .height(height)
            .child(element)
            .build(),
    )
}

#[test]
fn a_thread_with_dozens_of_agents_keeps_them_in_a_scrolling_list_inside_the_window() {
    let overview = overview_of(30);
    let edges = ScrollEdges::default();
    let app = mounted_card(&overview, &edges, 400.0, 600.0);
    let list = node_with_key(&app, AGENTS_KEY);
    let bounds = app.tree().rect(list).expect("the agent list is laid out");
    assert!(
        bounds.y + bounds.h <= 600.0,
        "the agent list ends inside the window: {bounds:?}"
    );
    let texts = test_support::editor::ui::painted_texts(&app);
    assert!(
        texts.iter().any(|text| text == "Agent 29"),
        "the last agent is in the list, reachable by scrolling"
    );
}

fn shade(app: &aqua::UiApp, key: &str) -> f32 {
    let node = node_with_key(app, key);
    match app
        .tree()
        .paint(node)
        .and_then(|paint| paint.background_paint)
    {
        Some(aqua::style::BackgroundPaint::LinearGradient { stops, .. }) => {
            stops.iter().map(|stop| stop.color.a).fold(0.0, f32::max)
        }
        other => panic!("the edge {key} paints a gradient, not {other:?}"),
    }
}

fn settle_edges(app: &mut aqua::UiApp, edges: &ScrollEdges) {
    let color = agents_edge_color(&ArtisanTheme::resolved());
    EdgeSurface {
        edges,
        scroller: AGENTS_KEY,
        top: AGENTS_EDGE_TOP,
        bottom: AGENTS_EDGE_BOTTOM,
        top_color: color,
        bottom_color: color,
        paint: EdgePaint::Gradient,
    }
    .advance(app, true, Instant::now());
}

#[test]
fn a_short_window_keeps_the_overview_inside_it_and_shades_the_agents_scrolled_out_of_view() {
    let overview = overview_of(30);
    let edges = ScrollEdges::default();
    let height = 360.0;
    let mut app = mounted_card(&overview, &edges, 400.0, height);
    let panel = app
        .tree()
        .rect(node_with_key(&app, "artisan-thread-overview"))
        .expect("the overview is laid out");
    assert!(
        panel.y + panel.h <= height,
        "the overview ends inside a {height} px window: {panel:?}"
    );
    let list = node_with_key(&app, AGENTS_KEY);
    let viewport = app.tree().rect(list).expect("the agent list is laid out");
    let content = app
        .tree()
        .content_size(list)
        .expect("the agent list measures its content");
    assert!(
        content.h > viewport.h + 1.0,
        "the agents that don't fit stay in the list and scroll: {content:?} in {viewport:?}"
    );

    settle_edges(&mut app, &edges);
    test_support::assert_near!(shade(&app, AGENTS_EDGE_TOP), 0.0);
    assert!(
        shade(&app, AGENTS_EDGE_BOTTOM) > 0.9,
        "the bottom edge is shaded while agents are hidden below"
    );

    app.tree_mut()
        .scroll_to(list, aqua_core::Point::new(0.0, content.h - viewport.h));
    app.layout().expect("lay out the scrolled list");
    settle_edges(&mut app, &edges);
    assert!(
        shade(&app, AGENTS_EDGE_TOP) > 0.9,
        "the top edge is shaded once agents are hidden above"
    );
    test_support::assert_near!(shade(&app, AGENTS_EDGE_BOTTOM), 0.0);
}

fn shell(id: &str, command: &str) -> BackgroundShell {
    BackgroundShell {
        id: serde_json::from_value(serde_json::json!(id)).expect("a shell item id"),
        command: command.into(),
        kind: ShellKind::Command,
    }
}

fn position(texts: &[String], wanted: &str) -> usize {
    texts
        .iter()
        .position(|text| text == wanted)
        .unwrap_or_else(|| panic!("{wanted:?} is painted on the overview: {texts:?}"))
}

#[test]
fn background_shells_list_under_the_agents_in_their_own_section() {
    let mut overview = overview_of(2);
    overview.shells = vec![
        shell("shell-0", "pnpm dev"),
        shell("shell-1", "cargo watch"),
    ];
    let edges = ScrollEdges::default();
    let app = mounted_card(&overview, &edges, 400.0, 600.0);
    let texts = test_support::editor::ui::painted_texts(&app);
    let last_agent = position(&texts, "Agent 1");
    let heading = position(&texts, "In the background");
    let first_shell = position(&texts, "pnpm dev");
    let second_shell = position(&texts, "cargo watch");
    assert!(
        last_agent < heading && heading < first_shell && first_shell < second_shell,
        "agents, then the background heading, then the shells in order: {texts:?}"
    );
}

#[test]
fn a_thread_with_only_background_shells_still_shows_the_overview() {
    let overview = Overview {
        project: None,
        machine: None,
        branch: None,
        context: None,
        goal: None,
        plan: artisan_api::Collection::default(),
        workflows: Vec::new(),
        agents: Vec::new(),
        shells: vec![shell("shell-0", "pnpm dev")],
    };
    let edges = ScrollEdges::default();
    let app = mounted_card(&overview, &edges, 400.0, 600.0);
    let texts = test_support::editor::ui::painted_texts(&app);
    position(&texts, "pnpm dev");
}

fn terminal(
    id: &str,
    command: &str,
    background: bool,
    watch: bool,
) -> artisan_api::InspectorTerminal {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "command": command,
        "cwd": null,
        "status": "running",
        "background": background,
        "watch": watch,
    }))
    .expect("an inspector terminal")
}

#[test]
fn only_background_terminals_list_and_clicking_one_does_nothing() {
    let shells = background_shells(&[
        terminal("shell-0", "\n  \npnpm dev\n--port 5173", true, false),
        terminal("shell-1", "cargo test", false, false),
        terminal("shell-2", "tail -f forge.log", true, true),
    ]);
    let listed: Vec<_> = shells
        .iter()
        .map(|shell| (shell.id.to_string(), shell.command.as_str(), shell.kind))
        .collect();
    assert_eq!(
        listed,
        vec![
            ("shell-0".to_owned(), "pnpm dev", ShellKind::Command),
            ("shell-2".to_owned(), "tail -f forge.log", ShellKind::Watch),
        ],
        "foreground terminals stay off the card; each shell shows its first command line"
    );

    let overview = Overview {
        project: None,
        machine: None,
        branch: None,
        context: None,
        goal: None,
        plan: artisan_api::Collection::default(),
        workflows: Vec::new(),
        agents: Vec::new(),
        shells,
    };
    let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
    let emit: Rc<dyn Fn(InspectorAction)> = {
        let opened = Rc::clone(&opened);
        Rc::new(move |action| opened.borrow_mut().push(action))
    };
    let mut app = mounted_card_emitting(&overview, &ScrollEdges::default(), 400.0, 600.0, &emit);
    test_support::editor::ui::click(&mut app, "artisan-overview-shell-shell-2");
    assert!(
        opened.borrow().is_empty(),
        "a background shell is listed for reading only"
    );
}

#[test]
fn an_active_goal_appears_between_the_facts_and_the_agents() {
    let mut overview = overview_of(1);
    overview.goal = Some(artisan_api::ThreadGoal {
        objective: artisan_api::TextContent::Inline(
            "Shrink app load and live SSE payloads below wire targets".into(),
        ),
        summary: "Shrink app load and live SSE payloads below wire targets".into(),
        state: artisan_api::ThreadGoalState::Active,
    });
    let edges = ScrollEdges::default();
    let app = mounted_card(&overview, &edges, 400.0, 600.0);
    node_with_key(&app, "artisan-overview-goal-0");
    let texts = test_support::editor::ui::painted_texts(&app);
    let branch = position(&texts, "master");
    let goal = position(
        &texts,
        "Shrink app load and live SSE payloads below wire targets",
    );
    let agent = position(&texts, "Agent 0");
    assert!(
        branch < goal && goal < agent,
        "facts, then goal, then agents in order: {texts:?}"
    );
}

#[test]
fn a_thread_with_only_a_goal_still_shows_the_overview() {
    let overview = Overview {
        project: None,
        machine: None,
        branch: None,
        context: None,
        goal: Some(artisan_api::ThreadGoal {
            objective: artisan_api::TextContent::Inline("Ship the goal row".into()),
            summary: "Ship the goal row".into(),
            state: artisan_api::ThreadGoalState::Active,
        }),
        plan: artisan_api::Collection::default(),
        workflows: Vec::new(),
        agents: Vec::new(),
        shells: Vec::new(),
    };
    let edges = ScrollEdges::default();
    let app = mounted_card(&overview, &edges, 400.0, 600.0);
    let texts = test_support::editor::ui::painted_texts(&app);
    position(&texts, "Ship the goal row");
}

#[test]
fn clicking_an_agent_opens_it_on_the_computer_that_runs_it() {
    let place = |fields: serde_json::Value| {
        let mut agent = serde_json::json!({
            "id": "agent",
            "label": "Solveig",
            "description": "Port the parser",
            "status": "running",
        });
        for (field, value) in fields.as_object().expect("the agent's place") {
            agent[field] = value.clone();
        }
        let agent: artisan_api::InspectorAgent =
            serde_json::from_value(agent).expect("an inspector agent");
        let mut overview = overview_of(1);
        overview.agents[0].id = agent.id.clone();
        overview.agents[0].target = AgentTarget::of(&agent);
        let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
        let emit: Rc<dyn Fn(InspectorAction)> = {
            let opened = Rc::clone(&opened);
            Rc::new(move |action| opened.borrow_mut().push(action))
        };
        let mut app =
            mounted_card_emitting(&overview, &ScrollEdges::default(), 400.0, 600.0, &emit);
        test_support::editor::ui::click(&mut app, "artisan-overview-agent-agent");
        opened.take()
    };
    let thread = artisan_api::ThreadId::from("thread-b");
    assert_eq!(
        place(serde_json::json!({})),
        [InspectorAction::OpenAgent(AgentTarget::WithinThread(
            "agent".into()
        ))]
    );
    assert_eq!(
        place(serde_json::json!({"thread": "thread-b"})),
        [InspectorAction::OpenAgent(AgentTarget::Thread(
            thread.clone()
        ))]
    );
    assert_eq!(
        place(serde_json::json!({
            "thread": "thread-b",
            "machine": {"id": "mch_studio", "label": "Studio"},
        })),
        [InspectorAction::OpenAgent(AgentTarget::ThreadElsewhere {
            host: editor_aqua::core::HostId("mch_studio".into()),
            thread,
        })]
    );
}

fn workflow(value: serde_json::Value) -> artisan_api::InspectorWorkflow {
    serde_json::from_value(value).expect("an inspector workflow")
}

#[test]
fn goal_checklist_and_workflow_each_get_a_heading_with_their_steps_under_it_before_the_agents() {
    let mut overview = overview_of(1);
    overview.goal = Some(artisan_api::ThreadGoal {
        objective: artisan_api::TextContent::Inline("Fix every cut corner".into()),
        summary: "Fix every cut corner".into(),
        state: artisan_api::ThreadGoalState::Active,
    });
    overview.plan = serde_json::from_value(serde_json::json!([
        {"text": "Read the audit", "status": "done"},
        {"text": "Open the PRs", "status": "in_progress"},
    ]))
    .expect("a checklist");
    overview.workflows = vec![workflow(serde_json::json!({
        "id": "wf",
        "name": "aqua-parity-swarm",
        "status": "running",
        "progress": {"phases": [
            {"title": "Implement", "agents": [
                {"label": "impl:metal", "state": "running"},
                {"label": "impl:webgpu", "state": "done"},
            ]},
            {"title": "Review"},
        ]},
    }))];
    let app = mounted_card(&overview, &ScrollEdges::default(), 400.0, 900.0);
    let texts = test_support::editor::ui::painted_texts(&app);
    let order = [
        "master",
        "Goal",
        "Fix every cut corner",
        "Checklist",
        "Read the audit",
        "Open the PRs",
        "aqua-parity-swarm",
        "Implement",
        "impl:metal",
        "impl:webgpu",
        "Review",
        "Agent 0",
    ]
    .map(|text| position(&texts, text));
    assert!(
        order.windows(2).all(|pair| pair[0] < pair[1]),
        "facts, then each heading followed by its steps, then the agents: {texts:?}"
    );
}

#[test]
fn a_stored_checklist_step_opens_the_checklist() {
    let overview = Overview {
        project: None,
        machine: None,
        branch: None,
        context: None,
        goal: None,
        plan: artisan_api::Collection::Stored(artisan_api::CollectionRef {
            source: artisan_api::ContentRef::from_text("forty steps"),
            count: 40,
        }),
        workflows: Vec::new(),
        agents: Vec::new(),
        shells: Vec::new(),
    };
    let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
    let emit: Rc<dyn Fn(editor_aqua::inspector::InspectorAction)> = {
        let opened = Rc::clone(&opened);
        Rc::new(move |action| opened.borrow_mut().push(action))
    };
    let mut app = mounted_card_emitting(&overview, &ScrollEdges::default(), 400.0, 600.0, &emit);
    test_support::editor::ui::click(&mut app, "artisan-overview-checklist-0");
    assert_eq!(
        *opened.borrow(),
        vec![editor_aqua::inspector::InspectorAction::OpenPlan]
    );
}
