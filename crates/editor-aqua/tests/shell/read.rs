use artisan_api::{
    EngineConfig, EngineId, ErrorKind, Item, ItemKind, ItemsPage, ProjectId, Run, RunId,
    RunOutcome, RunState, Seq, TextContent, Thread, ThreadId, UpdateThread, Usage,
};
use editor_aqua::conversation::controller::Conversation;
use editor_aqua::conversation::fold::{PlainSection, Row, Slot};
use editor_aqua::core::HostId;
use editor_aqua::shell::application::SectionViews;
use editor_aqua::shell::host::{Shell, ShellResources};
use editor_aqua::shell::root::RootViews;
use test_support::editor::forge::{StubForge, empty_state};
use test_support::editor::shell::{Motion, RootFrames, ThreadShell, headless, window_id};
use test_support::items::{assistant_reply, item};

const REPLY_SEQ: u64 = 4;
const RUN_SEQ: u64 = 5;

fn summary(thread: &ThreadId, read_seq: Seq, seq: Seq) -> Thread {
    Thread {
        id: thread.clone(),
        project_id: ProjectId::scratch(),
        title: Some("Unread reply".into()),
        config: EngineConfig::new(EngineId::Claude),
        activity_seq: RUN_SEQ,
        activity_at: 0,
        prompted_at: Some(0),
        read_seq,
        marked_unread: false,
        settled_seq: 0,
        seq,
        created_at: 0,
        updated_at: 0,
        archived: false,
        parent_thread_id: None,
        spawned_by: None,
        parked_until: None,
        background_work: false,
        queued: Vec::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    AtPaint,
    AfterPaint,
}

struct ReadScene {
    forge: StubForge,
    shell: Shell,
    resources: ShellResources,
    root: RootViews,
    runtime: aqua::Aqua,
    window: aqua::prelude::ObservedWindowState,
    host: HostId,
    acknowledgement: String,
    frames: u64,
}

impl ReadScene {
    fn open(
        name: &str,
        outcome: RunOutcome,
        last: (ItemKind, Slot),
        focus: Focus,
        window_height: Option<f32>,
        prepare: impl FnOnce(&mut Conversation),
    ) -> Self {
        let thread = ThreadId(name.into());
        let run = RunId(format!("{name}-run"));
        let mut state = empty_state();
        state.threads.push(summary(&thread, 1, RUN_SEQ));
        state.runs.push(Run {
            config: None,
            id: run.clone(),
            thread_id: thread.clone(),
            engine: EngineId::Claude,
            model: None,
            input_cutoff: 0,
            state: RunState::Finished {
                outcome,
                error: None,
                ended_at: 0,
            },
            usage: Usage::default(),
            session_id: None,
            seq: RUN_SEQ,
            started_at: 0,
            continuation: None,
            seat: artisan_api::Seat::Primary,
        });
        state.head = RUN_SEQ;
        let forge = editor_aqua::core::runtime::runtime()
            .block_on(StubForge::serve(state, axum::Router::new()));
        let mut opened = ThreadShell::open_stubbed(&forge, "read-host", name, Motion::Full);
        let (kind, slot) = last;
        let last = Item {
            position: 1,
            run_id: Some(run),
            ..item(format!("{name}-last"), thread.clone(), REPLY_SEQ, kind)
        };
        let mut window = opened.window("read");
        window.focused = focus == Focus::AtPaint;
        if let Some(height) = window_height {
            window.inner_size.height = f64::from(height);
            opened.resources.ui.set_viewport(1000.0, height, 1.0);
        }
        let host = opened.host.id.clone();
        let ThreadShell {
            mut shell,
            mut resources,
            ..
        } = opened;
        let conversation = shell
            .entry
            .workspace_mut()
            .expect("a signed-in shell on a thread shows a workspace")
            .conversation_mut();
        conversation
            .view
            .as_mut()
            .expect("an open thread has a view")
            .apply_page(
                editor_aqua::conversation::viewport::Fetch::Tail,
                ItemsPage {
                    items: vec![last.clone()],
                    runs: Vec::new(),
                    more: false,
                    work: Vec::new(),
                },
            );
        conversation.rows.make_mut().push((
            Row::Text {
                id: last.id,
                slot,
                block: 0,
                run: None,
            },
            1,
        ));
        conversation.landing = None;
        prepare(conversation);
        let mut root = RootViews::default();
        let element = root.build(&mut shell, &mut resources.ui, &window).unwrap();
        resources.ui.mount(|_| element).unwrap();
        resources.ui.build_frame().unwrap();
        Self {
            forge,
            shell,
            resources,
            root,
            runtime: headless(window.clone()),
            window,
            host,
            acknowledgement: format!("/threads/{thread}"),
            frames: 0,
        }
    }

    fn frame(&mut self) {
        self.frames += 1;
        let mut frames = RootFrames {
            root: &mut self.root,
            shell: &mut self.shell,
            ui: &mut self.resources.ui,
        };
        self.runtime
            .dispatch_frame_completed(&mut frames, window_id(), self.frames);
    }

    fn rebuild(&mut self) {
        let element = self
            .root
            .build(&mut self.shell, &mut self.resources.ui, &self.window)
            .unwrap();
        self.resources.ui.refresh(vec![element]).unwrap();
        self.resources.ui.build_frame().unwrap();
    }

    fn scroll_to_top(&mut self) {
        let transcript =
            editor_aqua::shell::wheel::keyed_node(&self.resources.ui, "conversation-transcript")
                .expect("an open thread shows its transcript");
        assert!(
            self.resources
                .ui
                .tree_mut()
                .scroll_to(transcript, aqua_core::Point::ZERO),
            "the transcript must be scrolled down to the end before the reader scrolls back up"
        );
        self.resources.ui.build_frame().unwrap();
    }

    fn focus(&mut self) {
        let mut frames = RootFrames {
            root: &mut self.root,
            shell: &mut self.shell,
            ui: &mut self.resources.ui,
        };
        self.runtime.dispatch_window_event(
            &mut frames,
            window_id(),
            &aqua::prelude::WindowEvent::Focused(window_id(), true),
        );
    }

    fn conversation(&mut self) -> &mut Conversation {
        self.shell
            .entry
            .workspace_mut()
            .expect("a signed-in shell on a thread shows a workspace")
            .conversation_mut()
    }

    fn acknowledged(&self) -> bool {
        self.shell
            .core
            .host(&self.host)
            .is_some_and(editor_aqua::core::HostData::has_requests_in_flight)
            || self.forge.asked("PATCH", &self.acknowledgement)
    }

    fn read_seq(&self) -> Option<Seq> {
        self.forge
            .take("PATCH", &self.acknowledgement)
            .json::<UpdateThread>()
            .read_seq
    }
}

#[test]
fn a_reply_stays_inaccessible_and_unread_until_the_layout_is_visible() {
    let exposed = |scene: &ReadScene| {
        scene
            .resources
            .ui
            .a11y_nodes()
            .unwrap()
            .2
            .into_iter()
            .any(|node| node.semantic.label == "The final reply.")
    };
    let mut scene = ReadScene::open(
        "landing-thread",
        RunOutcome::Done,
        (assistant_reply("The final reply."), Slot::Prose),
        Focus::AtPaint,
        None,
        |conversation| {
            conversation.landing = Some(editor_aqua::conversation::controller::Landing::Measuring);
        },
    );
    scene.frame();
    assert!(!exposed(&scene));
    assert!(!scene.acknowledged());
    scene.resources.ui.build_frame().unwrap();
    scene.frame();
    assert!(!scene.conversation().is_landing());
    assert!(!exposed(&scene));
    assert!(!scene.acknowledged());
    scene.rebuild();
    assert!(exposed(&scene));
    scene.frame();
    assert_eq!(scene.read_seq(), Some(RUN_SEQ));
}

#[test]
fn a_reply_painted_while_unfocused_is_read_once_the_window_gains_focus() {
    let mut scene = ReadScene::open(
        "read-thread",
        RunOutcome::Done,
        (
            assistant_reply("The videos are both under 20 MB now."),
            Slot::Prose,
        ),
        Focus::AfterPaint,
        None,
        |_| {},
    );
    scene.frame();
    assert!(
        !scene.acknowledged(),
        "a reply painted behind an unfocused window has not been read"
    );
    scene.focus();
    scene.frame();
    assert_eq!(
        scene.read_seq(),
        Some(RUN_SEQ),
        "focusing the window over an unchanged reply must mark the finished run read"
    );
}

#[test]
fn a_thread_ending_in_an_error_is_read_once_the_error_is_seen() {
    for focus in [Focus::AtPaint, Focus::AfterPaint] {
        let mut scene = ReadScene::open(
            "error-thread",
            RunOutcome::Failed,
            (
                ItemKind::Error {
                    kind: ErrorKind::Api,
                    message: TextContent::Inline("rate limited".into()),
                    retryable: true,
                },
                Slot::Plain(PlainSection::Error),
            ),
            focus,
            None,
            |_| {},
        );
        scene.frame();
        if focus == Focus::AfterPaint {
            scene.focus();
            scene.frame();
        }
        assert_eq!(
            scene.read_seq(),
            Some(RUN_SEQ),
            "seeing the error that ended a failed run must mark the thread read"
        );
    }
}

#[test]
fn a_reply_held_back_by_a_viewport_gap_is_read_once_the_gap_closes() {
    let mut scene = ReadScene::open(
        "gap-thread",
        RunOutcome::Done,
        (assistant_reply("Done."), Slot::Prose),
        Focus::AtPaint,
        None,
        |conversation| {
            conversation.view.as_mut().unwrap().viewport.gap = Some(REPLY_SEQ);
        },
    );
    scene.frame();
    let thread = ThreadId("gap-thread".into());
    let first = scene.forge.take("PATCH", &scene.acknowledgement);
    assert_eq!(
        first.json::<UpdateThread>().read_seq,
        Some(REPLY_SEQ),
        "with newer items still unloaded, only the seen reply is read"
    );
    first.respond(summary(&thread, REPLY_SEQ, RUN_SEQ + 1));
    let host = scene.host.clone();
    test_support::wait::wait_until(
        "the first read acknowledgement settles",
        test_support::wait::LIVENESS,
        || {
            scene.shell.core.drain_with(|_, _| {});
            scene
                .shell
                .core
                .host(&host)
                .is_some_and(|host| !host.has_requests_in_flight())
        },
    );
    scene.conversation().view.as_mut().unwrap().viewport.gap = None;
    scene.frame();
    assert_eq!(
        scene.read_seq(),
        Some(RUN_SEQ),
        "closing the gap under the unchanged reply must mark the finished run read"
    );
}

#[test]
fn a_last_reply_fully_on_screen_is_read_though_its_bottom_spacer_is_not() {
    for focus in [Focus::AtPaint, Focus::AfterPaint] {
        let mut scene = ReadScene::open(
            "spacer-thread",
            RunOutcome::Done,
            (
                assistant_reply("The reply fits above the composer."),
                Slot::Prose,
            ),
            Focus::AfterPaint,
            Some(260.0),
            |_| {},
        );
        scene.frame();
        scene.rebuild();
        for tick in 1..=4 {
            scene.root.advance_glides(
                &mut scene.shell,
                &mut scene.resources.ui,
                aqua::Instant::ZERO + std::time::Duration::from_millis(tick * 250),
            );
            scene.frame();
            scene.resources.ui.build_frame().unwrap();
        }
        scene.scroll_to_top();
        if focus == Focus::AtPaint {
            scene.focus();
        }
        scene.frame();
        if focus == Focus::AfterPaint {
            assert!(
                !scene.acknowledged(),
                "a reply painted behind an unfocused window has not been read"
            );
            scene.focus();
            scene.frame();
        }
        assert_eq!(
            scene.read_seq(),
            Some(RUN_SEQ),
            "a last reply whose text is fully visible must be read even while the scroll room below it for the composer runs off screen"
        );
    }
}

#[test]
fn a_read_that_fails_for_a_moment_is_retried_while_the_thread_stays_open() {
    let mut scene = ReadScene::open(
        "retry-thread",
        RunOutcome::Done,
        (assistant_reply("Done."), Slot::Prose),
        Focus::AtPaint,
        None,
        |_| {},
    );
    scene.frame();
    for _ in 0..5 {
        scene.forge.take("PATCH", &scene.acknowledgement).fail(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "database busy",
        );
    }
    let host = scene.host.clone();
    let thread = ThreadId("retry-thread".into());
    test_support::wait::wait_until(
        "the failed read rolls the thread back to unread",
        test_support::wait::LIVENESS,
        || {
            scene.shell.core.drain_with(|_, _| {});
            scene.shell.core.host(&host).is_some_and(|host| {
                !host.has_requests_in_flight()
                    && host.threads.get(&thread).is_some_and(Thread::is_unread)
            })
        },
    );
    scene.frame();
    assert_eq!(
        scene.read_seq(),
        Some(RUN_SEQ),
        "a thread still open on screen must be read again once Forge recovers"
    );
}
