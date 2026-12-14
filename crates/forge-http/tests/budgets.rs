#![cfg(target_os = "linux")]

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const IDLE_FOR: Duration = Duration::from_secs(600);
const STARTUP_YIELDS: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    limit: u64,
    reason: String,
}

fn budget(name: &str) -> Budget {
    let mut budgets: BTreeMap<String, Budget> =
        serde_json::from_str(include_str!("budgets/forge.json"))
            .expect("the budget file is valid JSON");
    budgets.remove(name).expect("the budget is in the file")
}

fn summarize(name: &str, measured: u64, limit: u64) {
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        use std::io::Write as _;
        let mut summary = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .expect("the job summary opens for appending");
        writeln!(
            summary,
            "| Budget | Measured | Limit |\n| --- | ---: | ---: |\n| `{name}` | {measured} | {limit} |"
        )
        .expect("the job summary accepts the Forge budget");
    }
}

struct Running {
    hub: forge_runs::Hub,
    member: forge_runs::runtime::Member,
    stop: tokio::sync::oneshot::Sender<()>,
    serving: tokio::task::JoinHandle<()>,
}

impl Running {
    fn overlapping(&self) -> bool {
        self.hub
            .generation()
            .is_some_and(forge_runs::runtime::Generation::overlapping)
    }

    async fn stop(self) {
        self.stop.send(()).expect("Forge is still serving");
        self.serving.await.expect("Forge stops cleanly");
    }
}

async fn generation(data: &std::path::Path, registry: &forge_runs::runtime::Registry) -> Running {
    let server = forge_http::start_generation(
        forge_http::ServeConfig {
            data_dir: data.to_owned(),
            listen: test_support::net::free_port_pair(),
        },
        registry.clone(),
        std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0)),
    )
    .await
    .expect("the generation starts");
    let hub = server.hub().clone();
    let member = server
        .hub()
        .generation()
        .expect("a managed generation")
        .member()
        .clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(server.run_until(async {
        stopped
            .await
            .expect("the test sends stop before dropping its sender");
    }));
    Running {
        hub,
        member,
        stop,
        serving,
    }
}

async fn activate(registry: &forge_runs::runtime::Registry, member: &forge_runs::runtime::Member) {
    forge_runs::runtime::request(member, &forge_runs::runtime::Command::Activate)
        .await
        .expect("the generation activates");
    registry
        .promote(member)
        .expect("the generation is promoted");
}

fn counting_runtime(wakeups: &Arc<AtomicU64>) -> tokio::runtime::Runtime {
    let counter = Arc::clone(wakeups);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .on_thread_unpark(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        })
        .build()
        .expect("the test runtime starts")
}

#[test]
fn quiet_overlapping_generations_sleep_instead_of_polling() {
    let name = "overlap_wakeups_per_ten_minutes";
    let budget = budget(name);
    let wakeups = Arc::new(AtomicU64::new(0));
    let runtime = counting_runtime(&wakeups);
    let directory = tempfile::tempdir().expect("a Forge data folder");
    let woke = runtime.block_on(async {
        let _store = forge_store::Store::open(directory.path()).expect("the store opens");
        let registry = forge_runs::runtime::Registry::open(directory.path())
            .expect("the generation registry opens");
        let old = generation(directory.path(), &registry).await;
        activate(&registry, &old.member).await;
        let new = generation(directory.path(), &registry).await;
        activate(&registry, &new.member).await;
        assert!(old.overlapping() && new.overlapping());
        for _ in 0..STARTUP_YIELDS {
            tokio::task::yield_now().await;
        }
        tokio::time::pause();
        let before = wakeups.load(Ordering::Relaxed);
        tokio::time::sleep(IDLE_FOR).await;
        let woke = wakeups.load(Ordering::Relaxed) - before;
        tokio::time::resume();
        new.stop().await;
        old.stop().await;
        woke
    });
    summarize(name, woke, budget.limit);
    assert!(
        woke <= budget.limit,
        "two quiet overlapping generations woke {woke} times in ten minutes against a budget of {}: {}",
        budget.limit,
        budget.reason
    );
}

#[test]
fn a_generation_that_cannot_be_reached_is_retried_ever_less_often() {
    let name = "unreachable_generation_wakeups_per_ten_minutes";
    let budget = budget(name);
    let wakeups = Arc::new(AtomicU64::new(0));
    let runtime = counting_runtime(&wakeups);
    let directory = tempfile::tempdir().expect("a Forge data folder");
    let woke = runtime.block_on(async {
        let _store = forge_store::Store::open(directory.path()).expect("the store opens");
        let registry = forge_runs::runtime::Registry::open(directory.path())
            .expect("the generation registry opens");
        let _listed = registry
            .register(forge_runs::runtime::Member {
                id: String::new(),
                control: "unreachable".to_owned(),
                token: "unreachable".to_owned(),
                address: std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 9)),
                pid: std::process::id(),
                protocol: forge_runs::runtime::PROTOCOL,
                schema: forge_store::Store::schema_version(),
            })
            .expect("the unreachable generation is listed");
        let running = generation(directory.path(), &registry).await;
        activate(&registry, &running.member).await;
        assert!(running.overlapping());
        for _ in 0..STARTUP_YIELDS {
            tokio::task::yield_now().await;
        }
        tokio::time::pause();
        let before = wakeups.load(Ordering::Relaxed);
        tokio::time::sleep(IDLE_FOR).await;
        let woke = wakeups.load(Ordering::Relaxed) - before;
        tokio::time::resume();
        running.stop().await;
        woke
    });
    summarize(name, woke, budget.limit);
    assert!(
        woke <= budget.limit,
        "a generation following one it cannot reach woke {woke} times in ten minutes against a budget of {}: {}",
        budget.limit,
        budget.reason
    );
}

fn idle_wakeups(listen: std::net::SocketAddr) -> u64 {
    let wakeups = Arc::new(AtomicU64::new(0));
    let runtime = counting_runtime(&wakeups);
    let directory = tempfile::tempdir().expect("a Forge data folder");
    runtime.block_on(async {
        let server = forge_http::start(forge_http::ServeConfig {
            data_dir: directory.path().to_owned(),
            listen,
        })
        .await
        .expect("Forge starts");
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let serving = tokio::spawn(server.run_until(async {
            stopped
                .await
                .expect("the test sends stop before dropping its sender");
        }));
        for _ in 0..STARTUP_YIELDS {
            tokio::task::yield_now().await;
        }
        let before = wakeups.load(Ordering::Relaxed);
        test_support::clock::paused(tokio::time::sleep(IDLE_FOR)).await;
        let woke = wakeups.load(Ordering::Relaxed) - before;
        stop.send(()).expect("Forge is still serving");
        serving.await.expect("Forge stops cleanly");
        woke
    })
}

#[test]
fn an_idle_forge_sleeps_instead_of_polling() {
    let name = "idle_wakeups_per_ten_minutes";
    let budget = budget(name);
    let woke = idle_wakeups(test_support::net::free_port_pair());
    summarize(name, woke, budget.limit);
    assert!(
        woke <= budget.limit,
        "an idle Forge woke {woke} times in ten minutes against a budget of {}: {}",
        budget.limit,
        budget.reason
    );
}

#[test]
fn a_forge_whose_browser_port_is_taken_retries_ever_less_often() {
    let name = "browser_port_taken_wakeups_per_ten_minutes";
    let budget = budget(name);
    let listen = test_support::net::free_port_pair();
    let _taken = std::net::TcpListener::bind(forge_browser::address_for(listen))
        .expect("the test holds the browser port");
    let woke = idle_wakeups(listen);
    summarize(name, woke, budget.limit);
    assert!(
        woke <= budget.limit,
        "a Forge whose browser port is taken woke {woke} times in ten minutes against a budget of {}: {}",
        budget.limit,
        budget.reason
    );
}

struct SeededWorkspace {
    observed: artisan_api::ThreadId,
    background: Vec<artisan_api::ThreadId>,
    bg_runs: Vec<artisan_api::RunId>,
}

async fn seed_workspace(store: &forge_store::Store) -> SeededWorkspace {
    let mut projects = Vec::with_capacity(25);
    for idx in 0..25 {
        let project = store
            .create_project(artisan_api::CreateProject {
                id: artisan_api::ProjectId::new(),
                path: format!("/workspace/artisan-project-{idx:02}"),
                name: Some(format!("Project {idx:02}")),
            })
            .await
            .expect("seed project");
        projects.push(project.id);
    }
    store
        .set_setting(
            "global_prompt".to_owned(),
            serde_json::Value::String("Always verify transport budgets thoroughly. ".repeat(400)),
        )
        .await
        .expect("seed global prompt");
    for idx in 0..10 {
        store
            .set_setting(
                format!("pref_{idx}"),
                serde_json::Value::String(format!("value-{idx}")),
            )
            .await
            .expect("seed setting");
    }
    let mut top_threads = Vec::with_capacity(180);
    for idx in 0..180 {
        let mut config = artisan_api::EngineConfig::new(artisan_api::EngineId::Claude);
        config.model = Some("claude-sonnet-4-6".into());
        let thread = store
            .create_thread(artisan_api::CreateThread {
                id: artisan_api::ThreadId::new(),
                project_id: projects[idx % projects.len()].clone(),
                title: Some(format!(
                    "Investigate transport benchmark scenario #{idx:03}"
                )),
                config: config.clone(),
                parent_thread_id: None,
                spawned_by: None,
            })
            .await
            .expect("seed top-level thread");
        let run = store
            .upsert_run(done_run(
                &thread.id,
                config,
                i64::try_from(idx).expect("thread index fits i64"),
            ))
            .await
            .expect("seed done run");
        if idx >= 10 {
            store
                .settle_thread(&thread.id, run.seq)
                .await
                .expect("settle historical thread");
        }
        top_threads.push(thread.id);
    }
    for idx in 0..150 {
        store
            .create_thread(artisan_api::CreateThread {
                id: artisan_api::ThreadId::new(),
                project_id: projects[idx % projects.len()].clone(),
                title: Some(format!("Background worker subagent #{idx:03}")),
                config: artisan_api::EngineConfig::new(artisan_api::EngineId::Claude),
                parent_thread_id: Some(top_threads[idx % top_threads.len()].clone()),
                spawned_by: None,
            })
            .await
            .expect("seed child thread");
    }
    let observed = top_threads[0].clone();
    seed_transcript_items(store, &observed).await;
    let background = vec![
        top_threads[1].clone(),
        top_threads[2].clone(),
        top_threads[3].clone(),
    ];
    let mut bg_runs = Vec::with_capacity(background.len());
    for thread_id in &background {
        let run_id = artisan_api::RunId::new();
        store
            .upsert_run(running_run(&run_id, thread_id, 100))
            .await
            .expect("seed active run");
        bg_runs.push(run_id);
    }
    SeededWorkspace {
        observed,
        background,
        bg_runs,
    }
}

fn done_run(
    thread_id: &artisan_api::ThreadId,
    config: artisan_api::EngineConfig,
    seed: i64,
) -> artisan_api::Run {
    let seed_u64 = u64::try_from(seed).expect("non-negative seed");
    artisan_api::Run {
        config: Some(config),
        id: artisan_api::RunId::new(),
        thread_id: thread_id.clone(),
        engine: artisan_api::EngineId::Claude,
        model: Some("claude-sonnet-4-6".into()),
        input_cutoff: seed_u64,
        state: artisan_api::RunState::Finished {
            outcome: artisan_api::RunOutcome::Done,
            error: None,
            ended_at: 2000 + seed,
        },
        usage: artisan_api::Usage {
            input: 4500 + seed_u64,
            output: 1200,
            reasoning: 0,
            cache_read: 32_000,
            cache_write: None,
            cache_ttl_seconds: None,
            context_used: Some(36_500),
            context_window: Some(200_000),
            cost_usd: Some(0.04),
        },
        session_id: Some(format!("sess_{seed_u64:016x}_redundant_on_wire")),
        seq: 0,
        started_at: 1000 + seed,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

fn running_run(
    id: &artisan_api::RunId,
    thread_id: &artisan_api::ThreadId,
    input: u64,
) -> artisan_api::Run {
    let mut config = artisan_api::EngineConfig::new(artisan_api::EngineId::Claude);
    config.model = Some("claude-sonnet-4-6".into());
    artisan_api::Run {
        config: Some(config),
        id: id.clone(),
        thread_id: thread_id.clone(),
        engine: artisan_api::EngineId::Claude,
        model: Some("claude-sonnet-4-6".into()),
        input_cutoff: 1,
        state: artisan_api::RunState::Running,
        usage: artisan_api::Usage {
            input,
            output: input / 4,
            reasoning: 0,
            cache_read: 25_000,
            cache_write: None,
            cache_ttl_seconds: None,
            context_used: Some(25_000 + input),
            context_window: Some(200_000),
            cost_usd: Some(0.02),
        },
        session_id: Some("sess_running_payload_stripped_on_wire".into()),
        seq: 0,
        started_at: 5000,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

async fn seed_transcript_items(store: &forge_store::Store, thread_id: &artisan_api::ThreadId) {
    for idx in 0..80 {
        let kind = match idx % 4 {
            0 => artisan_api::ItemKind::UserMessage {
                text: format!(
                    "Turn {}: inspect the transport layer and verify payload budgets.",
                    idx / 4
                )
                .into(),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: None,
            },
            1 => artisan_api::ItemKind::Tool {
                tool: artisan_api::ToolKind::Read {
                    path: format!("crates/forge-http/src/module_{idx}.rs"),
                    range: Some((1, 120)),
                },
                title: None,
                output: Some(artisan_api::Output::from_text(&format!(
                    "read 120 lines from module_{idx}.rs"
                ))),
                exit_code: None,
                approval: None,
            },
            2 => artisan_api::ItemKind::Tool {
                tool: artisan_api::ToolKind::Shell {
                    command: format!("cargo test -p forge-http test_{idx}").into(),
                    cwd: Some("/workspace/artisan-project-00".into()),
                    background: false,
                    watch: false,
                },
                title: None,
                output: Some(artisan_api::Output::from_text(&format!(
                    "test result: ok. {idx} passed; 0 failed"
                ))),
                exit_code: Some(0),
                approval: None,
            },
            _ => artisan_api::ItemKind::AssistantMessage {
                text: format!(
                    "Completed check #{idx}: compact state omits done runs, strips unused fields, and streams flushed zstd SSE frames."
                )
                .into(),
                phase: artisan_api::Phase::Final,
            },
        };
        store
            .upsert_item(forge_store::NewItem {
                id: artisan_api::ItemId::new(),
                thread_id: thread_id.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: artisan_api::Status::Done,
                kind,
            })
            .await
            .expect("seed transcript item");
    }
}

async fn paired_wire_client(
    store: &forge_store::Store,
    address: std::net::SocketAddr,
) -> (reqwest::Client, String) {
    let invite = forge_http::invite(store).await.expect("create invite");
    let identity = artisan_api::tls::Identity::generate("budget-client").expect("client identity");
    let fingerprint =
        artisan_api::tls::fingerprint_of(&invite.forge_certificate).expect("forge fingerprint");
    let client = reqwest::Client::builder()
        .use_preconfigured_tls(
            artisan_api::tls::client_config(&identity, &fingerprint).expect("client tls"),
        )
        .zstd(false)
        .build()
        .expect("wire client");
    let base = format!("https://localhost:{}", address.port());
    let paired = client
        .post(format!("{base}/pair"))
        .json(&artisan_api::PairRequest {
            code: invite.code,
            device_name: "budget-client".into(),
        })
        .send()
        .await
        .expect("pair request");
    assert!(paired.status().is_success(), "budget client must pair");
    (client, base)
}

async fn fetch_raw_and_zstd(client: &reqwest::Client, url: &str) -> (Vec<u8>, Vec<u8>) {
    let raw = client
        .get(url)
        .send()
        .await
        .expect("raw request")
        .bytes()
        .await
        .expect("raw bytes")
        .to_vec();
    let zstd_resp = client
        .get(url)
        .header("accept-encoding", "zstd")
        .send()
        .await
        .expect("zstd request");
    assert_eq!(
        zstd_resp.headers()["content-encoding"],
        "zstd",
        "zstd request must return content-encoding: zstd"
    );
    let zstd = zstd_resp.bytes().await.expect("zstd bytes").to_vec();
    (raw, zstd)
}

async fn settle_browser_listener(client: &reqwest::Client, base: &str) {
    use futures::StreamExt as _;
    let resp = client
        .get(format!("{base}/events?since=0&browsers=true&deltas=true"))
        .send()
        .await
        .expect("warmup stream");
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    while let Some(chunk) = stream.next().await {
        buf.push_str(&String::from_utf8_lossy(&chunk.expect("warmup chunk")));
        while let Some(end) = buf.find("\n\n") {
            let block: String = buf.drain(..end + 2).collect();
            for line in block.lines() {
                if let Some(data) = line.strip_prefix("data: ")
                    && let Ok(env) = serde_json::from_str::<artisan_api::Envelope>(data)
                    && matches!(
                        env.event,
                        artisan_api::Event::Browsers { browsers, .. }
                            if !matches!(browsers, artisan_api::Browsers::Starting { .. })
                    )
                {
                    return;
                }
            }
        }
    }
}

async fn measure_sse_bytes(
    client: &reqwest::Client,
    url: &str,
    zstd: bool,
    trigger: impl Future<Output = ()>,
) -> Vec<u8> {
    use futures::StreamExt as _;
    let mut req = client.get(url);
    if zstd {
        req = req.header("accept-encoding", "zstd");
    }
    let resp = req.send().await.expect("sse connect");
    if zstd {
        assert_eq!(
            resp.headers()["content-encoding"],
            "zstd",
            "zstd SSE stream must return content-encoding: zstd"
        );
    }
    let mut stream = resp.bytes_stream();
    let mut total = Vec::new();
    let first = stream
        .next()
        .await
        .expect("initial hello chunk")
        .expect("initial chunk bytes");
    total.extend_from_slice(&first);
    trigger.await;
    while let Some(chunk) = stream.next().await {
        total.extend_from_slice(&chunk.expect("sse chunk bytes"));
    }
    total
}

async fn emit_live_workload(store: &forge_store::Store, workspace: &SeededWorkspace) {
    let obs_run = artisan_api::RunId::new();
    for step in 0_u64..30 {
        store
            .upsert_run(running_run(&obs_run, &workspace.observed, 1000 + step * 50))
            .await
            .expect("observed usage tick");
    }
    for step in 0_usize..60 {
        let idx = step % workspace.background.len();
        store
            .upsert_run(running_run(
                &workspace.bg_runs[idx],
                &workspace.background[idx],
                2000 + u64::try_from(step).expect("step fits u64") * 40,
            ))
            .await
            .expect("background usage tick");
    }
    for idx in 0..80 {
        let item_id = artisan_api::ItemId::new();
        let thread_id = workspace.background[idx % workspace.background.len()].clone();
        for status in [artisan_api::Status::Running, artisan_api::Status::Done] {
            store
                .upsert_item(forge_store::NewItem {
                    id: item_id.clone(),
                    thread_id: thread_id.clone(),
                    run_id: None,
                    parent_id: None,
                    native_id: None,
                    status,
                    kind: artisan_api::ItemKind::AssistantMessage {
                        text: format!("Background update {idx}").into(),
                        phase: artisan_api::Phase::Final,
                    },
                })
                .await
                .expect("background noop item");
        }
    }
    for thread_id in workspace.background.iter().take(2) {
        let item_id = artisan_api::ItemId::new();
        for status in [artisan_api::Status::AwaitingUser, artisan_api::Status::Done] {
            store
                .upsert_item(forge_store::NewItem {
                    id: item_id.clone(),
                    thread_id: thread_id.clone(),
                    run_id: None,
                    parent_id: None,
                    native_id: None,
                    status,
                    kind: artisan_api::ItemKind::Question {
                        blocking: true,
                        questions: artisan_api::Collection::Inline(Vec::new()),
                        answers: None,
                        answer_text: None,
                    },
                })
                .await
                .expect("background waiting item");
        }
    }
    for step in 0_i64..10 {
        store.publish_live(artisan_api::Event::EngineDiscovery {
            engine: artisan_api::EngineId::Claude,
            discovery: artisan_api::DiscoveryState::Fresh {
                observed_at: 9000 + step,
            },
            revision: Some(100 + u64::try_from(step).expect("non-negative step")),
        });
    }
    store.publish_live(artisan_api::Event::Reset);
}

fn check_budget(name: &str, measured: u64) {
    let limit = budget(name);
    summarize(name, measured, limit.limit);
    assert!(
        measured <= limit.limit,
        "{name} measured {measured} bytes against budget {}: {}",
        limit.limit,
        limit.reason
    );
}

#[test]
fn data_transport_payloads_stay_within_wire_budgets() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("budget runtime");
    let directory = tempfile::tempdir().expect("a Forge data folder");
    runtime.block_on(async {
        let server = forge_http::start(forge_http::ServeConfig {
            data_dir: directory.path().to_owned(),
            listen: std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0)),
        })
        .await
        .expect("Forge starts");
        let address = server.local_addr().expect("Forge address");
        let store = server.store().clone();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let serving = tokio::spawn(server.run_until(async {
            stopped.await.expect("stop signal");
        }));
        measure_transport_budgets(&store, address).await;
        stop.send(()).expect("Forge is still serving");
        serving.await.expect("Forge stops cleanly");
    });
}

async fn measure_transport_budgets(store: &forge_store::Store, address: std::net::SocketAddr) {
    let workspace = seed_workspace(store).await;
    let (client, base) = paired_wire_client(store, address).await;
    settle_browser_listener(&client, &base).await;

    let (state_raw, state_zstd) =
        fetch_raw_and_zstd(&client, &format!("{base}/state?compact=true")).await;
    let state: artisan_api::State =
        serde_json::from_slice(&state_raw).expect("decode compact state");
    assert_eq!(
        state.threads.len(),
        107,
        "compact state keeps 100 newest top-level threads plus 7 unsettled threads"
    );
    assert!(
        state.threads.iter().all(|t| t.parent_thread_id.is_none()),
        "compact state sidebar excludes child subagent threads"
    );
    assert!(
        !state.settings.contains_key("global_prompt"),
        "state excludes global_prompt"
    );
    assert!(
        state.runs.iter().all(|r| r.status().is_live()),
        "compact state includes active runs only"
    );
    check_budget("app_load_raw_bytes", state_raw.len() as u64);
    check_budget("app_load_zstd_bytes", state_zstd.len() as u64);

    let engines_rev = state.engines_revision.expect("engines_revision");
    let browsers_rev = state.browsers_revision.expect("browsers_revision");
    let switch_url = format!(
        "{base}/events?since={}&summary=true&thread={}&browsers=true&deltas=true&engines_since={engines_rev}&browsers_since={browsers_rev}",
        state.head, workspace.observed
    );
    let switch_burst = measure_sse_bytes(&client, &switch_url, false, async {
        store.publish_live(artisan_api::Event::Reset);
    })
    .await;
    let switch_text = String::from_utf8_lossy(&switch_burst);
    assert!(
        !switch_text.contains("\"type\":\"engine\""),
        "matching engines_since skips initial engine burst"
    );
    assert!(
        !switch_text.contains("\"type\":\"browsers\""),
        "matching browsers_since skips initial browsers burst"
    );
    check_budget("thread_switch_sse_burst_bytes", switch_burst.len() as u64);

    let (sidebar_raw, sidebar_zstd) = fetch_raw_and_zstd(
        &client,
        &format!("{base}/threads?archived=false&limit=100&compact=true"),
    )
    .await;
    let sidebar: artisan_api::ThreadsPage =
        serde_json::from_slice(&sidebar_raw).expect("decode sidebar page");
    assert_eq!(
        sidebar.threads.len(),
        100,
        "sidebar page returns 100 top-level threads"
    );
    assert!(
        sidebar.threads.iter().all(|t| t.parent_thread_id.is_none()),
        "sidebar page excludes child subagent threads"
    );
    check_budget("sidebar_page_zstd_bytes", sidebar_zstd.len() as u64);

    let (open_raw, open_zstd) = fetch_raw_and_zstd(
        &client,
        &format!(
            "{base}/threads/{}/transcript?limit=40&compact=true",
            workspace.observed
        ),
    )
    .await;
    let transcript: artisan_api::ItemsPage =
        serde_json::from_slice(&open_raw).expect("decode transcript");
    assert_eq!(
        transcript.items.len() + transcript.work.len(),
        40,
        "transcript returns 40 visible rows, each folded run of tools counting as one"
    );
    assert!(
        transcript
            .runs
            .iter()
            .all(|r| r.session_id.is_none() && r.config.is_none()),
        "compact transcript strips session_id and config from runs"
    );
    check_budget("thread_open_zstd_bytes", open_zstd.len() as u64);

    let stream_zstd = measure_sse_bytes(&client, &switch_url, true, async {
        emit_live_workload(store, &workspace).await;
    })
    .await;
    check_budget("live_stream_burst_zstd_bytes", stream_zstd.len() as u64);
}
