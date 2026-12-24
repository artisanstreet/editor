use super::*;
use crate::{Residency, ResidentNews, fake_engine};
use artisan_api::{EngineConfig, EngineId, RunStatus};
use std::fs::File;
use std::path::PathBuf;
use test_support::wait::{LIVENESS, within};
use tokio_util::sync::CancellationToken;

struct Scene {
    dir: tempfile::TempDir,
    job: File,
    end: File,
    turn: Turn,
    residency: Residency,
    news: mpsc::UnboundedReceiver<ResidentNews>,
}

impl Scene {
    fn new(env: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let gate = |name: &str| -> (PathBuf, File) {
            let path = dir.path().join(name);
            let gate = File::create(&path).unwrap();
            gate.lock().unwrap();
            (path, gate)
        };
        let (job_path, job) = gate("job-gate");
        let (end_path, end) = gate("end-gate");
        let (job_path, end_path) = (job_path.to_string_lossy(), end_path.to_string_lossy());
        let mut launch_env = vec![
            ("ARTISAN_TEST_JOB_GATE", &*job_path),
            ("ARTISAN_TEST_END_GATE", &*end_path),
        ];
        launch_env.extend_from_slice(env);
        let turn = Turn {
            thread_id: ThreadId::new(),
            engine: EngineId::OpenCode,
            binary: fake_engine::binary(),
            home: dir.path().join("home"),
            cwd: dir.path().to_owned(),
            config: EngineConfig::new(EngineId::OpenCode),
            session_id: Some("root".to_owned()),
            input: UserInput {
                text: "build it".to_owned(),
                ..Default::default()
            },
            launch: fake_engine::launch("opencode-background", &launch_env),
            trace_dir: None,
        };
        let (residency, news) = Residency::channel();
        Self {
            dir,
            job,
            end,
            turn,
            residency,
            news,
        }
    }

    fn io(&self) -> RunIo {
        let (events, mut received) = mpsc::channel(256);
        tokio::spawn(async move { while received.recv().await.is_some() {} });
        RunIo {
            inbox: mpsc::channel(8).1,
            events,
            cancel: CancellationToken::new(),
            residency: self.residency.clone(),
        }
    }

    async fn park_and_wake(&mut self) {
        let parked = OpenCodeHarness.run(self.turn.clone(), self.io());
        done(&within("the turn parks", LIVENESS, parked).await);
        self.job.unlock().unwrap();
        let news = within("the session wakes", LIVENESS, self.news.recv()).await;
        assert!(matches!(news, Some(ResidentNews::Woke { .. })), "{news:?}");
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }
}

fn done(outcome: &Outcome) {
    assert_eq!(
        outcome.run_outcome().status(),
        RunStatus::Done,
        "{outcome:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_woken_session_is_taken_over_with_its_changed_settings() {
    let mut scene = Scene::new(&[]);
    scene.park_and_wake().await;
    let mut turn = scene.turn.clone();
    turn.launch
        .env
        .push(("ANOTHER_SETTING".to_owned(), "1".to_owned()));
    turn.config.model = Some("opencode/big-pickle".to_owned());
    scene.end.unlock().unwrap();
    let woken = OpenCodeHarness.resume(turn, scene.io());
    done(&within("the woken run ends", LIVENESS, woken).await);
    assert_eq!(
        scene.read("prompts").lines().count(),
        1,
        "the session that woke answers without another prompt"
    );
    assert!(scene.read("requests").contains("big-pickle"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_dies_after_it_woke_is_resumed_in_a_new_process() {
    let mut scene = Scene::new(&[("ARTISAN_TEST_DIES", "1")]);
    scene.park_and_wake().await;
    scene.end.unlock().unwrap();
    let woken = OpenCodeHarness.resume(scene.turn.clone(), scene.io());
    done(&within("the woken run ends", LIVENESS, woken).await);
    assert!(
        scene
            .read("prompts")
            .contains("Continue from where you left off")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wake_whose_session_is_gone_ends_without_an_error() {
    let scene = Scene::new(&[]);
    let woken = OpenCodeHarness.resume(scene.turn.clone(), scene.io());
    done(&within("the woken run ends", LIVENESS, woken).await);
}
