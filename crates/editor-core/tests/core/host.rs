use artisan_api::{ProjectId, ProjectRepository};
use editor_core::{CoreEvent, HostChange, HostEvent};
use std::time::Duration;
use test_support::clock::ManualClock;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::{HeldRequest, empty_state};

fn branch(name: &str) -> ProjectRepository {
    ProjectRepository {
        branch: Some(name.to_owned()),
        host: Some("github".to_owned()),
        web_url: None,
        worktree: None,
    }
}

fn project() -> artisan_api::Project {
    artisan_api::Project {
        id: ProjectId("project".into()),
        path: "/work/project".into(),
        name: "project".into(),
        seq: 1,
        created_at: 0,
        removed: false,
        web_url: None,
    }
}

const REPOSITORY: &str = "/projects/project/repository";

fn next_read(forge: &mut StubbedHost, clock: &ManualClock, changed: &mut bool) -> HeldRequest {
    let project = ProjectId("project".into());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        forge.core.drain_with(|_, event| {
            if matches!(
                event,
                CoreEvent::Host {
                    event: HostEvent::Changed(HostChange::Repository),
                    ..
                }
            ) {
                *changed = true;
            }
        });
        clock.advance(Duration::from_secs(3));
        forge.host_mut().load_repository(&project, false);
        if let Some(read) = forge.forge.try_take("GET", REPOSITORY) {
            return read;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the Editor never re-read the repository"
        );
        std::thread::park_timeout(Duration::from_millis(1));
    }
}

#[test]
fn rereading_an_unchanged_repository_leaves_the_window_alone() {
    let clock = ManualClock::starting_at(0);
    let mut state = empty_state();
    state.projects.push(project());
    let mut forge = StubbedHost::start_with_clock(state, axum::Router::new(), clock.clock());
    let mut changed = false;
    let mut read = next_read(&mut forge, &clock, &mut changed);
    for (answer, shown, expected) in [
        (
            Some(branch("main")),
            "the first read shows the branch",
            true,
        ),
        (
            Some(branch("main")),
            "a periodic re-read of the same branch must not rebuild the window",
            false,
        ),
        (Some(branch("feature")), "a switched branch is shown", true),
        (None, "leaving git is shown", true),
    ] {
        read.respond(answer.clone());
        changed = false;
        read = next_read(&mut forge, &clock, &mut changed);
        assert_eq!(changed, expected, "{shown}");
        assert_eq!(
            forge.host().repository(&ProjectId("project".into())),
            answer.as_ref(),
            "{shown}"
        );
    }
}

fn numbered(index: usize) -> ProjectId {
    ProjectId(format!("project-{index}"))
}

fn repository_path(index: usize) -> String {
    format!("/projects/project-{index}/repository")
}

fn asking_for_repositories(projects: usize) -> StubbedHost {
    let mut state = empty_state();
    state
        .projects
        .extend((0..projects).map(|index| artisan_api::Project {
            id: numbered(index),
            path: format!("/work/project-{index}"),
            ..project()
        }));
    let mut stubbed = StubbedHost::start(state, axum::Router::new());
    for index in 0..projects {
        stubbed.host_mut().load_repository(&numbered(index), false);
    }
    stubbed
}

#[test]
fn repositories_still_waiting_when_the_connection_drops_are_read_once_it_is_back() {
    let mut stubbed = asking_for_repositories(6);
    let reads: Vec<_> = (0..4)
        .map(|index| stubbed.take("GET", &repository_path(index)))
        .collect();
    stubbed.forge.stop_streaming();
    stubbed.settle("the connection to drop", |core, host| {
        core.host(host).is_some_and(|host| !host.is_live())
    });
    for read in reads {
        read.fail(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "internal",
            "busy",
        );
    }
    stubbed.settle("the interrupted reads", |core, host| {
        core.host(host)
            .is_some_and(|host| !host.has_requests_in_flight())
    });
    stubbed.forge.resume_streaming();
    for index in 4..6 {
        stubbed.take("GET", &repository_path(index));
    }
}

#[test]
fn every_requested_repository_is_read_although_few_are_read_at_a_time() {
    const PROJECTS: usize = 11;
    let mut stubbed = asking_for_repositories(PROJECTS);
    for index in 0..PROJECTS {
        let read = stubbed.take("GET", &repository_path(index));
        if index % 2 == 0 {
            read.respond(Some(branch("main")));
        } else {
            read.fail(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "internal",
                "busy",
            );
        }
    }
    stubbed.settle("the last repository", |core, host| {
        core.host(host)
            .is_some_and(|host| host.repository(&numbered(PROJECTS - 1)).is_some())
    });
}

#[test]
fn engine_deltas_update_in_place_and_models_and_commands_load_on_demand() {
    use artisan_api::{
        DiscoveryState, EngineId, EngineStatus, Event, InstallState, Model, SignInState,
        SlashCommand, UsageLimits,
    };

    let mut state = empty_state();
    state.engines.push(EngineStatus {
        discovery: DiscoveryState::Unknown,
        engine: EngineId::Claude,
        install: InstallState::Installed {
            version: "1.0.0".into(),
            update: None,
        },
        sign_in: SignInState::Unknown,
        models: std::sync::Arc::from([Model {
            id: "claude-default".into(),
            name: "Default".into(),
            ..Model::default()
        }]),
        default_model: Some("claude-default".into()),
        commands: std::sync::Arc::from([]),
        usage: None,
        integrity: None,
        versions: std::sync::Arc::from([]),
        partial_models: true,
        partial_commands: true,
        accounts: Vec::new(),
        primary_pooling: artisan_api::Pooling::Included,
    });
    let mut forge = StubbedHost::start(state, axum::Router::new());

    forge.forge.publish(Event::EngineSignIn {
        engine: EngineId::Claude,
        sign_in: SignInState::SignedIn {
            account: Some("user@example.com".into()),
            plan: None,
        },
        revision: Some(2),
    });
    forge.forge.publish(Event::EngineDiscovery {
        engine: EngineId::Claude,
        discovery: DiscoveryState::Fresh { observed_at: 42 },
        revision: Some(3),
    });
    forge.forge.publish(Event::EngineUsage {
        engine: EngineId::Claude,
        usage: Some(UsageLimits {
            windows: Vec::new(),
            spend: None,
            read_at: 99,
        }),
        revision: Some(4),
    });
    forge.apply_published();
    let claude = forge.host().engines[&EngineId::Claude].clone();
    assert!(matches!(claude.sign_in, SignInState::SignedIn { .. }));
    assert_eq!(claude.discovery, DiscoveryState::Fresh { observed_at: 42 });
    assert_eq!(claude.usage.as_ref().map(|u| u.read_at), Some(99));

    forge.host_mut().load_engine_models();
    let req = forge.forge.take("GET", "/engines");
    let mut full = claude;
    full.models = std::sync::Arc::from([
        Model {
            id: "claude-default".into(),
            name: "Default".into(),
            ..Model::default()
        },
        Model {
            id: "claude-extra".into(),
            name: "Extra".into(),
            ..Model::default()
        },
    ]);
    full.partial_models = false;
    req.respond(vec![full]);
    forge.settle("full models arrive", |core, host| {
        core.host(host)
            .and_then(|data| data.engines.get(&EngineId::Claude))
            .is_some_and(|status| !status.partial_models && status.models.len() == 2)
    });

    forge.host_mut().load_engine_commands(EngineId::Claude);
    let cmd_req = forge.forge.take("GET", "/engines/claude/commands");
    cmd_req.respond(vec![SlashCommand {
        name: "compact".into(),
        description: "Compact context".into(),
        hint: None,
    }]);
    forge.settle("slash commands arrive", |core, host| {
        core.host(host)
            .and_then(|data| data.engines.get(&EngineId::Claude))
            .is_some_and(|status| !status.partial_commands && status.commands.len() == 1)
    });
}

#[test]
fn run_usage_delta_updates_active_run_in_place() {
    use artisan_api::{EngineId, Event, Run, RunId, RunState, ThreadId, Usage};
    let mut state = empty_state();
    let thread_id = ThreadId::from("thr_usage");
    let run_id = RunId::from("run_usage");
    state.runs.push(Run {
        config: None,
        id: run_id.clone(),
        thread_id: thread_id.clone(),
        engine: EngineId::Claude,
        model: Some("claude-sonnet-4-6".into()),
        input_cutoff: 1,
        state: RunState::Running,
        usage: Usage::default(),
        session_id: None,
        seq: 1,
        started_at: 100,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    });
    let mut forge = StubbedHost::start(state, axum::Router::new());
    forge.forge.publish(Event::RunUsage {
        id: run_id.clone(),
        thread_id: thread_id.clone(),
        usage: Usage {
            input: 500,
            output: 200,
            reasoning: 0,
            cache_read: 400,
            cache_write: None,
            cache_ttl_seconds: None,
            context_used: Some(900),
            context_window: Some(200_000),
            cost_usd: Some(0.01),
        },
    });
    forge.apply_published();
    let run = &forge.host().runs[&thread_id];
    assert_eq!(run.id, run_id);
    assert_eq!(run.usage.input, 500);
    assert_eq!(run.usage.output, 200);
    assert_eq!(run.usage.context_used, Some(900));
}
