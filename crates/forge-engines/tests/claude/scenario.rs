use super::{ClaudeHarness, InputGrace, WallClock};
use crate::{
    Harness as _, Input, Outcome, Residency, ResidentNews, RunIo, Turn, UserInput, fake_engine,
};
use artisan_api::{EngineConfig, EngineId, ThreadId};
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub(super) fn turn(dir: &Path, scenario: &str, env: &[(&str, &str)]) -> Turn {
    Turn {
        thread_id: ThreadId::from(
            dir.file_name()
                .expect("a scenario runs in its own temporary folder")
                .to_string_lossy()
                .into_owned(),
        ),
        engine: EngineId::Claude,
        binary: fake_engine::binary(),
        home: dir.join("data/engines/claude/home"),
        cwd: dir.to_owned(),
        config: EngineConfig::new(EngineId::Claude),
        session_id: Some("s1".to_owned()),
        input: UserInput {
            text: "go".to_owned(),
            ..UserInput::default()
        },
        launch: fake_engine::launch(scenario, env),
        trace_dir: None,
    }
}

pub(super) struct Running {
    outcome: JoinHandle<Outcome>,
    inputs: mpsc::Sender<Input>,
    cancel: CancellationToken,
    drained: JoinHandle<()>,
    news: mpsc::UnboundedReceiver<ResidentNews>,
    residency: Residency,
}

impl Running {
    pub(super) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(super) async fn steer(&self, text: &str) {
        let steer = UserInput {
            text: text.to_owned(),
            ..UserInput::default()
        };
        self.inputs.send(Input::Steer(steer)).await.unwrap();
    }

    pub(super) async fn outcome(&mut self, within: Duration) -> Option<Outcome> {
        tokio::time::timeout(within, &mut self.outcome)
            .await
            .ok()
            .map(|joined| joined.expect("the harness task completes"))
    }

    pub(super) async fn drained(self) {
        self.drained.await.unwrap();
    }

    pub(super) async fn close_residents(&self) {
        self.residency.close();
        tokio::time::timeout(test_support::wait::LIVENESS, self.residency.closed())
            .await
            .expect("parked sessions close within the liveness bound once Forge stops");
    }

    pub(super) async fn news(&mut self) -> ResidentNews {
        tokio::time::timeout(test_support::wait::LIVENESS, self.news.recv())
            .await
            .expect("the parked session reports within the liveness bound")
            .expect("the parked session's news channel stays open")
    }
}

#[derive(Debug)]
pub(super) struct Elapsed;

impl InputGrace for Elapsed {
    fn length(&self) -> Duration {
        Duration::ZERO
    }

    fn countdown(&self) -> futures::future::BoxFuture<'static, ()> {
        Box::pin(std::future::ready(()))
    }
}

pub(super) fn start(turn: Turn) -> Running {
    start_with(turn, std::sync::Arc::new(WallClock))
}

pub(super) fn start_with(turn: Turn, grace: std::sync::Arc<dyn InputGrace>) -> Running {
    launch(turn, grace, false)
}

pub(super) fn resume_with(turn: Turn, grace: std::sync::Arc<dyn InputGrace>) -> Running {
    launch(turn, grace, true)
}

fn launch(turn: Turn, grace: std::sync::Arc<dyn InputGrace>, woken: bool) -> Running {
    let (inputs, inbox) = mpsc::channel(8);
    let (events, mut received) = mpsc::channel(256);
    let (residency, news) = Residency::channel();
    let cancel = CancellationToken::new();
    let io = RunIo {
        inbox,
        events,
        cancel: cancel.clone(),
        residency: residency.clone(),
    };
    let harness = ClaudeHarness::new(grace);
    let outcome = tokio::spawn(if woken {
        harness.resume(turn, io)
    } else {
        harness.run(turn, io)
    });
    let drained = tokio::spawn(async move { while received.recv().await.is_some() {} });
    Running {
        outcome,
        inputs,
        cancel,
        drained,
        news,
        residency,
    }
}

pub(super) fn traces(dir: &Path) -> String {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap_or_default())
        .collect()
}
