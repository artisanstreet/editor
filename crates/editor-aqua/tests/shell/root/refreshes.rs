use super::keyed;
use super::transcript::{Reader, messages};
use aqua::prelude::DisplayItem;
use aqua_core::{ImageId, InputEvent, Key, KeyEvent, Modifiers};
use aqua_ui::tree::NodeKind;
use artisan_api::daemon::board::{Board, Entry, Source};
use artisan_api::daemon::{BOARD, ENABLED};
use artisan_api::{
    BlobHash, BlobRef, EditTotals, EngineId, Event, FileChange, FileOp, InspectorSummary, Item,
    ItemId, ItemKind, Project, ProjectId, ProjectRepository, Run, RunId, RunState, Seat, Seq,
    Status, ThreadEdits, ToolKind, Usage,
};
use editor_aqua::conversation::fold::Row;
use editor_aqua::core::Screen;
use editor_aqua::shell::rebuild_stats::{Tally, take_tally};
use editor_aqua::shell::wheel::keyed_node;
use editor_assets::AssetId;
use std::time::Duration;
use test_support::editor::forge::{HeldRequest, png};
use test_support::editor::shell::{Motion, window_id};
use test_support::editor::ui::click;
use test_support::items::{assistant_reply, item, read_tool};
use test_support::wait::{LIVENESS, wait_until};

const FRAME: Duration = Duration::from_millis(17);
const SIDEBAR: &str = editor_aqua::sidebar::view::ROOT_KEY;
const HEADER: &str = "artisan-page-header";
const TITLE: &str = "artisan-thread-title";

fn listed<'a>(id: &str, title: impl Into<Option<&'a str>>, seq: Seq) -> Event {
    let title = title.into();
    Event::Thread {
        thread: serde_json::from_value(serde_json::json!({
            "id": id,
            "project_id": "project",
            "title": title,
            "config": {"engine": "claude"},
            "activity_seq": seq,
            "activity_at": 1_699_999_999_000_i64,
            "read_seq": seq,
            "seq": seq,
            "created_at": 0,
            "updated_at": 0,
            "archived": false,
        }))
        .expect("a thread"),
    }
}

fn working(thread: &str, seq: Seq) -> Event {
    Event::Run {
        run: Run {
            config: None,
            id: RunId(format!("{thread}-turn")),
            thread_id: thread.into(),
            engine: EngineId::Claude,
            model: None,
            input_cutoff: 0,
            state: RunState::Running,
            usage: Usage::default(),
            session_id: None,
            seq,
            started_at: 1_700_000_000_000,
            continuation: None,
            seat: Seat::Primary,
        },
    }
}

fn tool(thread: &str, id: &str, seq: Seq, status: Status) -> Event {
    Event::Item {
        item: Item {
            status,
            run_id: Some(RunId(format!("{thread}-turn"))),
            position: 100 + seq / 2,
            ..item(id, thread, seq, read_tool(format!("docs/{id}.md")))
        },
    }
}

fn edit(thread: &str, id: &str, seq: Seq) -> Event {
    let whole = Item {
        run_id: Some(RunId(format!("{thread}-turn"))),
        position: 100 + seq / 2,
        ..item(
            id,
            thread,
            seq,
            ItemKind::Tool {
                tool: ToolKind::Edit {
                    changes: vec![FileChange {
                        path: "src/garden.rs".into(),
                        op: FileOp::Modify,
                        diff: Some("+a line\n".repeat(400).into()),
                    }]
                    .into(),
                },
                title: None,
                output: None,
                exit_code: None,
                approval: None,
            },
        )
    };
    Event::Item {
        item: whole.for_transcript(),
    }
}

fn project(id: &ProjectId) -> Event {
    Event::Project {
        project: Project {
            id: id.clone(),
            path: "/work/project".into(),
            name: "project".into(),
            seq: 199,
            created_at: 0,
            removed: false,
            web_url: None,
        },
    }
}

fn on_github() -> ProjectRepository {
    ProjectRepository {
        branch: Some("main".into()),
        host: Some("github".into()),
        web_url: Some("https://github.com/artisan/garden".into()),
        worktree: None,
    }
}

fn count(tally: &Tally, event: &str) -> u32 {
    tally.events.get(event).copied().unwrap_or(0)
}

impl Reader {
    fn apply(&mut self, events: impl IntoIterator<Item = Event>) {
        for event in events {
            self.forge.publish(event);
        }
        let head = self.forge.head();
        wait_until("the published events", LIVENESS, || {
            self.runtime.dispatch_wake(&mut self.app, window_id());
            self.app
                .shell
                .core
                .hosts()
                .any(|(_, host)| host.snapshot_head() == Some(head))
        });
    }

    fn asked(&mut self, path: &str) -> HeldRequest {
        let mut request = None;
        wait_until(path, LIVENESS, || {
            self.present(FRAME);
            request = self.forge.try_take("GET", path);
            request.is_some()
        });
        request.expect("invariant: waiting ends with the request")
    }

    fn icon(&self, project: &ProjectId) -> Option<ImageId> {
        let mode = self.app.shell.preferences.theme().colors.mode;
        let (_, host) = self.app.shell.core.hosts().next()?;
        editor_aqua::ui::project_mark::icon(host, project, mode).map(|image| image.id())
    }

    fn shows(&self, key: &str, image: ImageId) -> bool {
        let tree = self.app.ui.ui().tree();
        tree.traverse().into_iter().any(|node| {
            matches!(
                &tree.get(node).expect("a mounted node").kind,
                NodeKind::Media(media) if media.image.as_ref().is_some_and(|shown| shown.id() == image)
            ) && self.inside(key, node)
        })
    }

    fn answer_repository(&mut self, project: &ProjectId, request: HeldRequest) {
        self.rest();
        take_tally();
        request.respond(Some(on_github()));
        wait_until("the repository", LIVENESS, || {
            self.runtime.dispatch_wake(&mut self.app, window_id());
            self.app
                .shell
                .core
                .hosts()
                .any(|(_, host)| host.repository(project).is_some())
        });
        self.present(FRAME);
        assert_eq!(take_tally().rebuilds, 0);
    }

    fn inside(&self, key: &str, node: aqua_core::NodeId) -> bool {
        let tree = self.app.ui.ui().tree();
        let around = keyed_node(self.app.ui.ui(), key)
            .unwrap_or_else(|| panic!("{key} is not on the screen"));
        std::iter::successors(Some(node), |node| tree.get(*node)?.parent)
            .any(|above| above == around)
    }

    fn paints(&mut self, key: &str, asset: AssetId) -> bool {
        let artwork = editor_assets::get(asset).source;
        self.app
            .ui
            .ui_mut()
            .tree_mut()
            .emit_scene()
            .into_iter()
            .filter(|(_, item)| {
                matches!(item, DisplayItem::SvgMask { source, .. } if source.contains(artwork))
            })
            .any(|(node, _)| self.inside(key, node))
    }

    fn reads(&self, key: &str, text: &str) -> bool {
        let tree = self.app.ui.ui().tree();
        tree.traverse().into_iter().any(|node| {
            matches!(
                &tree.get(node).expect("a mounted node").kind,
                NodeKind::Text(content) if content.text() == text
            ) && self.inside(key, node)
        })
    }

    fn animate_frame(&mut self) {
        self.draw(FRAME);
        let now = self.runtime.clock() + FRAME;
        self.runtime.draw_ready(&mut self.app, now);
    }

    fn header_title(&self) -> String {
        let ui = self.app.ui.ui();
        let node = keyed_node(ui, TITLE).expect("the header names the open thread");
        match &ui.tree().get(node).expect("a mounted title").kind {
            NodeKind::Text(text) => text.text().to_owned(),
            other @ (NodeKind::Box(_)
            | NodeKind::Media(_)
            | NodeKind::Scroll(_)
            | NodeKind::Canvas(_)
            | NodeKind::Viewport3D(_)) => panic!("the title is {other:?}"),
        }
    }

    fn rest(&mut self) {
        for _ in 0..60 {
            take_tally();
            self.present(FRAME);
            let tally = take_tally();
            if tally.rebuilds == 0 && count(&tally, "section_refresh") == 0 {
                return;
            }
        }
        panic!("the window never came to rest: {:?}", take_tally());
    }

    fn assert_changes_move(
        &mut self,
        thread: &str,
        panel: &str,
        shown: fn(u64, u64) -> Vec<String>,
    ) {
        let summary = format!("/threads/{thread}/inspector");
        self.forge
            .take("GET", &summary)
            .respond(InspectorSummary::default());
        self.apply([working(thread, 300)]);
        self.rest();
        take_tally();
        for (edited, seq, added, removed) in [
            ("first", 400, 3, 1),
            ("second", 402, 12, 5),
            ("second", 404, 7, 2),
        ] {
            let totals = EditTotals { added, removed };
            self.forge
                .publish_counted(edit(thread, edited, seq), ThreadEdits::Edited(totals));
            self.apply([]);
            self.present(FRAME);
            for text in shown(added, removed) {
                assert!(
                    self.reads(panel, &text),
                    "{panel} misses {text} during the turn"
                );
            }
        }
        assert_eq!(take_tally().rebuilds, 0);
        self.forge.publish_counted(
            tool(thread, "second", 406, Status::Failed),
            ThreadEdits::Unedited,
        );
        self.apply([]);
        self.present(FRAME);
        assert!(!self.reads(panel, "Changes"), "{panel} still lists changes");
        assert!(
            !self.forge.asked("GET", &summary),
            "counting lines never asks Forge for the summary"
        );
    }

    fn beside_another_thread() -> Self {
        let mut reader = Self::open(messages(1), Motion::Reduced);
        reader.apply([listed("thread", "Open", 200), listed("other", "Other", 201)]);
        reader.rest();
        reader
    }
}

#[test]
fn a_tool_call_in_the_open_thread_refreshes_the_transcript_once_per_update_and_nothing_wider() {
    let mut reader = Reader::beside_another_thread();
    reader.apply([working("thread", 300)]);
    reader.rest();
    for call in 0..12 {
        let id = format!("read-{call}");
        let updates = [
            tool("thread", &id, 400 + 2 * call, Status::Running),
            tool("thread", &id, 401 + 2 * call, Status::Done),
        ];
        let sent = u32::try_from(updates.len()).expect("two updates");
        take_tally();
        reader.apply(updates);
        reader.draw(FRAME);
        let tally = take_tally();
        assert_eq!(tally.rebuilds, 0, "call {call}: {tally:?}");
        assert_eq!(count(&tally, "page_subtree"), 0, "call {call}: {tally:?}");
        assert!(
            (1..=sent).contains(&count(&tally, "transcript_subtree")),
            "call {call}: {tally:?}"
        );
    }
}

#[test]
fn the_inspector_counts_changed_lines_while_the_turn_runs() {
    let mut reader = Reader::beside_a_panel("thread", messages(1));
    reader.apply([listed("thread", "Open", 200)]);
    reader.runtime.dispatch_input(
        &mut reader.app,
        window_id(),
        &InputEvent::KeyDown(KeyEvent {
            key: Key::Char('b'),
            modifiers: Modifiers::CONTROL.union(Modifiers::ALT),
            repeat: false,
        }),
    );
    reader.assert_changes_move("thread", "artisan-thread-inspector", |added, removed| {
        vec![format!("+{added}"), format!("−{removed}")]
    });
}

#[test]
fn the_assistants_panel_counts_changed_lines_while_the_turn_runs() {
    let chat = ProjectId::scratch().conversation();
    let mut reader = Reader::beside_a_panel(chat.as_str(), messages(1));
    reader.apply([
        Event::Setting {
            key: ENABLED.into(),
            value: true.into(),
        },
        listed(chat.as_str(), "Assistant", 200),
    ]);
    reader.assert_changes_move(chat.as_str(), "artisan-daemon-card", |added, removed| {
        vec![format!("+{added}  −{removed}")]
    });
}

#[test]
fn a_busy_background_thread_moves_its_row_and_never_the_transcript() {
    let mut reader = Reader::beside_another_thread();
    take_tally();
    reader.apply([working("other", 300)]);
    for call in 0..12 {
        let id = format!("read-{call}");
        reader.apply([
            tool("other", &id, 400 + 2 * call, Status::Running),
            tool("other", &id, 401 + 2 * call, Status::Done),
        ]);
        reader.draw(FRAME);
    }
    reader.apply([Event::Item {
        item: item("answer", "other", 500, assistant_reply("Done.")),
    }]);
    reader.draw(FRAME);
    let tally = take_tally();
    assert_eq!(tally.rebuilds, 0, "{tally:?}");
    for section in ["page_subtree", "transcript_subtree", "composer_subtree"] {
        assert_eq!(count(&tally, section), 0, "{tally:?}");
    }
    assert_eq!(
        count(&tally, "sidebar_subtree"),
        1,
        "only the run that started moves the row: {tally:?}"
    );
}

#[test]
fn a_project_icon_that_loads_while_the_window_rests_shows_in_the_sidebar_and_the_header() {
    let id = ProjectId("project".into());
    let mut reader = Reader::open(messages(1), Motion::Reduced);
    reader.apply([project(&id), listed("thread", "Open", 200)]);
    let read = reader.asked("/projects/project/icon");
    reader.rest();
    take_tally();
    read.respond(Some(BlobRef {
        hash: BlobHash("icon".into()),
        bytes: 64,
    }));
    let download = reader.asked("/blobs/icon");
    reader.rest();
    download.respond_bytes("image/png", png(10));
    wait_until("the decoded icon", LIVENESS, || {
        reader.draw(FRAME);
        reader.icon(&id).is_some()
    });
    let icon = reader.icon(&id).expect("the icon was decoded");
    for section in [SIDEBAR, HEADER] {
        assert!(reader.shows(section, icon), "{section} misses the icon");
    }
    assert_eq!(take_tally().rebuilds, 0);
}

#[test]
fn a_repository_read_while_a_new_thread_rests_marks_the_project_tab_and_its_open_menu() {
    const TAB: &str = "composer-project";
    const CHOICE: &str = "composer-project-project";
    let id = ProjectId("project".into());
    let mut reader = Reader::open(messages(1), Motion::Reduced);
    reader.apply([project(&id)]);
    let host = reader
        .app
        .shell
        .core
        .hosts()
        .map(|(config, _)| config.id.clone())
        .next()
        .expect("the connected computer");
    reader.app.shell.core.navigate(Screen::NewThread {
        host,
        project: Some(id.clone()),
    });
    let read = reader.asked("/projects/project/repository");
    reader.rest();
    click(reader.app.ui.ui_mut(), TAB);
    reader.rest();
    for place in [TAB, CHOICE] {
        assert!(!reader.paints(place, AssetId::SVGL_GITHUB), "{place}");
    }
    reader.answer_repository(&id, read);
    for place in [TAB, CHOICE] {
        assert!(
            reader.paints(place, AssetId::SVGL_GITHUB),
            "{place} keeps the folder of a project on GitHub"
        );
    }
}

#[test]
fn a_repository_read_while_the_assistants_home_rests_names_the_project_after_it() {
    const HOME: &str = "daemon-home";
    let id = ProjectId("project".into());
    let mut board = Board {
        cursor: 1,
        ..Board::default()
    };
    board.update(
        Entry {
            project: id.clone(),
            source: Source {
                thread: id.conversation(),
                item: ItemId::from("report"),
                seq: 1,
            },
            at: 1,
            text: "The beds are planted".into(),
        },
        1,
    );
    let mut reader = Reader::open(messages(1), Motion::Reduced);
    reader.apply([
        Event::Setting {
            key: BOARD.into(),
            value: serde_json::to_value(board).expect("a board"),
        },
        Event::Setting {
            key: ENABLED.into(),
            value: true.into(),
        },
        project(&id),
    ]);
    reader.app.shell.core.navigate(Screen::Home);
    let icon = reader.asked("/projects/project/icon");
    icon.respond(None::<BlobRef>);
    let read = reader.asked("/projects/project/repository");
    reader.rest();
    assert!(reader.reads(HOME, "project"));
    reader.answer_repository(&id, read);
    assert!(
        reader.reads(HOME, "artisan/garden"),
        "Home keeps the folder name"
    );
    assert!(
        reader.paints(HOME, AssetId::SVGL_GITHUB),
        "Home keeps the folder mark"
    );
}

#[test]
fn typing_a_title_updates_the_header_text_and_builds_the_header_only_at_the_end() {
    const NAME: &str = "Water the plants on the balcony";
    let mut reader = Reader::open(messages(1), Motion::Full);
    reader.apply([
        project(&ProjectId("project".into())),
        listed("thread", None, 200),
    ]);
    reader.rest();
    reader.apply([listed("thread", NAME, 201)]);
    let mut typed = vec![reader.header_title()];
    take_tally();
    let mut headers = 0;
    while headers == 0 {
        assert!(typed.len() < 60, "the title never finished: {typed:?}");
        reader.animate_frame();
        typed.push(reader.header_title());
        let tally = take_tally();
        assert_eq!(tally.rebuilds, 0, "{tally:?}");
        for section in ["page_subtree", "transcript_subtree", "composer_subtree"] {
            assert_eq!(count(&tally, section), 0, "{tally:?}");
        }
        headers = count(&tally, "header_subtree");
    }
    assert!(
        typed.is_sorted_by_key(String::len),
        "the title only grows: {typed:?}"
    );
    typed.dedup();
    assert!(typed.len() > 5, "the title is typed in steps: {typed:?}");
    assert_eq!(reader.header_title(), NAME);
}

#[test]
fn saving_the_sidebar_refreshes_nothing() {
    let mut reader = Reader::beside_another_thread();
    let saved = reader.directory.path().join("snapshots");
    let read = || {
        std::fs::read_dir(&saved)
            .into_iter()
            .flatten()
            .map(|entry| std::fs::read(entry.expect("a saved sidebar").path()).expect("read it"))
            .collect::<Vec<_>>()
    };
    let before = read();
    reader.apply([listed("other", "Renamed", 600)]);
    reader.rest();
    take_tally();
    wait_until("the rename to reach the disk", LIVENESS, || {
        reader.draw(FRAME);
        read() != before
    });
    reader.draw(FRAME);
    let tally = take_tally();
    assert_eq!(tally.rebuilds, 0, "{tally:?}");
    assert_eq!(count(&tally, "section_refresh"), 0, "{tally:?}");
}

#[test]
fn a_turn_that_starts_shows_in_the_composer_the_tail_and_the_row_in_the_same_frame() {
    let mut reader = Reader::beside_another_thread();
    assert!(keyed(reader.app.ui.ui(), "composer-stop").is_none());
    take_tally();
    reader.apply([working("thread", 300)]);
    let tally = take_tally();
    assert_eq!(tally.rebuilds, 0, "{tally:?}");
    assert_eq!(count(&tally, "page_subtree"), 1, "{tally:?}");
    assert_eq!(count(&tally, "sidebar_subtree"), 1, "{tally:?}");
    reader
        .app
        .ui
        .ui_mut()
        .build_frame()
        .expect("lay out the frame");
    assert!(keyed(reader.app.ui.ui(), "composer-stop").is_some());
    assert!(
        reader
            .conversation()
            .rows
            .iter()
            .any(|(row, _)| matches!(row, Row::Status(run) if run.0 == "thread-turn"))
    );
}
