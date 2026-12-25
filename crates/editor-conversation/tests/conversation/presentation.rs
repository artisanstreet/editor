use super::{
    BodyKey, BodySource, BodyText, LoadedBody, MarkdownOwners, MarkdownRender, PresentationScope,
};
use crate::conversation::controller::Conversation;
use crate::conversation::fold::{Slot, TextSection};
use crate::conversation::mentions::TITLE_RECHECK;
use aqua_text::document::{SelectionDocumentId, SelectionSource, SelectionSourceId, SourceSlice};
use artisan_api::{CatalogSkill, ItemId, ThreadId};
use editor_core::Screen;
use editor_ui::markdown::presenter::{HeatmapServices, ProjectedMarkdown, SelectionPlace};
use editor_ui::markdown::visual::{BodyContext, BodyTone};
use editor_ui::markdown::{MarkdownEngine, ShapedSource};
use editor_ui::theme::ArtisanTheme;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::editor::ui::ui_app;

struct Open {
    stub: StubbedHost,
    thread: ThreadId,
    markdown: MarkdownOwners,
    scope: PresentationScope,
    shown: Vec<ProjectedMarkdown>,
    _conversation: Conversation,
}

fn open() -> Open {
    let mut stub = StubbedHost::start(empty_state(), axum::Router::new());
    let thread = ThreadId("open".into());
    let host = stub.host.clone();
    stub.core.navigate(Screen::Thread {
        host: host.clone(),
        thread: thread.clone(),
    });
    let mut conversation = Conversation::new(&stub.core);
    conversation.open_thread(&mut stub.core, host, thread.clone());
    let scope =
        PresentationScope::capture(&conversation, &stub.core).expect("the open thread has a scope");
    let mut markdown = MarkdownOwners::new(SelectionDocumentId(1));
    let mut app = ui_app(600.0, 400.0);
    markdown.rebind(&mut app, Some(scope.clone()));
    Open {
        stub,
        thread,
        markdown,
        scope,
        shown: Vec::new(),
        _conversation: conversation,
    }
}

fn thread(id: &str, title: &str) -> artisan_api::Thread {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "project_id": "project",
        "title": title,
        "config": {"engine": "claude"},
        "activity_seq": 1,
        "read_seq": 1,
        "seq": 1,
        "created_at": 0,
        "updated_at": 0,
        "archived": false,
    }))
    .expect("thread")
}

fn user(item: &str) -> BodyKey {
    BodyKey {
        item: ItemId(item.into()),
        slot: Slot::Text(TextSection::User),
    }
}

fn catalog(open: &mut Open, skills: Vec<CatalogSkill>) {
    let host = open.stub.host_mut();
    let mark = host.catalog_mark();
    assert_eq!(
        host.adopt_skill_catalog(skills, mark),
        editor_core::Adoption::Adopted
    );
}

fn skill(name: &str) -> CatalogSkill {
    serde_json::from_value(serde_json::json!({
        "id": name,
        "name": name,
        "origin": "user",
        "enabled": true,
        "file_count": 1,
        "byte_count": 1,
        "engines": [],
    }))
    .expect("skill")
}

fn prepare(open: &mut Open, engine: &MarkdownEngine, item: &str, text: &str) {
    open.markdown
        .prepare_on_realization(
            &open.scope,
            user(item),
            item,
            engine,
            BodyText::Sent {
                text: BodySource::Text(text),
                images: 0,
            },
            1,
        )
        .expect("prepared message");
    let presenter = &open.markdown.bodies[&user(item)].presenter;
    let theme = ArtisanTheme::resolved();
    let rows = presenter.projected_count().expect("a prepared message");
    open.shown.extend((0..rows).map(|row| {
        presenter
            .render_projected(
                row,
                BodyContext::plain(&theme, BodyTone::Foreground),
                SelectionPlace {
                    document: SelectionDocumentId(1),
                    order: &[1],
                },
                |row, index| SelectionSourceId((row * 1024 + index) as u64),
            )
            .expect("a shown message row")
    }));
}

fn remarked(open: &Open) -> Vec<BodyKey> {
    let mut keys: Vec<BodyKey> = open.markdown.mention_epochs().into_keys().collect();
    keys.sort();
    keys
}

const MESSAGES: [(&str, &str); 5] = [
    ("chip", "please run $review now"),
    ("code", "please keep ` $review` literal"),
    ("plain", "nothing to see"),
    ("quote", ">$review"),
    ("table", "| a | b |\n| --- | --- |\n|$review|other|"),
];

#[test]
fn a_new_skill_changes_only_the_messages_that_show_it_as_a_chip() {
    let mut open = open();
    let engine = MarkdownEngine::new();
    let start = Instant::now();
    open.markdown
        .sync_mentions(open.stub.host(), &open.thread, start);
    for (item, text) in MESSAGES {
        prepare(&mut open, &engine, item, text);
    }
    assert_eq!(remarked(&open), <[BodyKey; 0]>::default());

    catalog(&mut open, vec![skill("review")]);
    open.markdown
        .sync_mentions(open.stub.host(), &open.thread, start);

    assert_eq!(
        remarked(&open),
        [user("chip"), user("quote"), user("table")]
    );
}

#[test]
fn removing_a_skill_unchips_quoted_and_compact_table_mentions() {
    let mut open = open();
    let engine = MarkdownEngine::new();
    let start = Instant::now();
    catalog(&mut open, vec![skill("review")]);
    open.markdown
        .sync_mentions(open.stub.host(), &open.thread, start);
    for (item, text) in MESSAGES {
        prepare(&mut open, &engine, item, text);
    }

    catalog(&mut open, Vec::new());
    open.markdown
        .sync_mentions(open.stub.host(), &open.thread, start);

    assert_eq!(
        remarked(&open),
        [user("chip"), user("quote"), user("table")]
    );
}

#[test]
fn an_unrelated_skill_keeps_every_prepared_message_current() {
    let mut open = open();
    let engine = MarkdownEngine::new();
    let start = Instant::now();
    catalog(&mut open, vec![skill("review")]);
    open.markdown
        .sync_mentions(open.stub.host(), &open.thread, start);
    for (item, text) in MESSAGES {
        prepare(&mut open, &engine, item, text);
    }
    let leaves: Vec<_> = MESSAGES
        .iter()
        .map(|(item, _)| {
            open.markdown.bodies[&user(item)]
                .presenter
                .projected_leaf_info(0)
                .expect("a prepared leaf")
        })
        .collect();

    catalog(&mut open, vec![skill("review"), skill("unused")]);
    open.markdown
        .sync_mentions(open.stub.host(), &open.thread, start);
    for (item, text) in MESSAGES {
        prepare(&mut open, &engine, item, text);
    }

    assert_eq!(remarked(&open), <[BodyKey; 0]>::default());
    for ((item, _), leaf) in MESSAGES.iter().zip(&leaves) {
        assert!(
            open.markdown.bodies[&user(item)]
                .presenter
                .projected_leaf_is_current(0, leaf),
            "{item} was prepared again"
        );
    }
}

#[test]
fn a_rename_inside_the_recheck_window_shows_at_its_end_and_an_idle_host_arms_nothing() {
    let mut open = open();
    open.stub
        .host_mut()
        .threads
        .insert(ThreadId("other".into()), thread("other", "Sidebar lag"));
    let start = Instant::now();
    open.markdown
        .sync_mentions(open.stub.host(), &open.thread, start);
    open.markdown.sync_mentions(
        open.stub.host(),
        &open.thread,
        start + Duration::from_millis(200),
    );
    assert_eq!(open.markdown.recheck_at(), None);

    open.stub
        .host_mut()
        .threads
        .insert(ThreadId("other".into()), thread("other", "Sidebar fix"));
    open.markdown.sync_mentions(
        open.stub.host(),
        &open.thread,
        start + Duration::from_millis(500),
    );
    assert!(
        open.markdown
            .vocabulary()
            .mentions("@Sidebar fix")
            .is_empty()
    );
    assert_eq!(open.markdown.recheck_at(), Some(start + TITLE_RECHECK));

    open.markdown
        .sync_mentions(open.stub.host(), &open.thread, start + TITLE_RECHECK);
    assert_eq!(open.markdown.vocabulary().mentions("@Sidebar fix").len(), 1);
    assert_eq!(open.markdown.recheck_at(), None);
}

fn text_on_screen(app: &aqua::UiApp, start: &str) -> aqua_core::NodeId {
    app.tree()
        .traverse()
        .into_iter()
        .find(|node| {
            matches!(
                app.tree().get(*node).map(|record| &record.kind),
                Some(aqua_ui::tree::NodeKind::Text(text)) if text.text().starts_with(start)
            )
        })
        .unwrap_or_else(|| panic!("{start:?} is on screen"))
}

struct Transcript {
    app: aqua::UiApp,
    markdown: Rc<RefCell<MarkdownOwners>>,
    scope: PresentationScope,
    sources: Rc<Cell<u64>>,
    loaded: HashMap<BodyKey, LoadedBody>,
    neighbour: Option<SelectionSource>,
}

fn reply_key() -> BodyKey {
    BodyKey {
        item: ItemId("reply".into()),
        slot: Slot::Prose,
    }
}

fn paragraphs(count: usize) -> Vec<String> {
    (0..count)
        .map(|paragraph| format!("Paragraph {paragraph} of the reply."))
        .collect()
}

impl Transcript {
    fn new() -> Self {
        let Open {
            markdown, scope, ..
        } = open();
        let fonts = aqua_text::SharedFonts::new();
        editor_ui::fonts::register_bundled_fonts(&fonts);
        let mut app = aqua::UiApp::new(fonts, aqua_text::SharedRuns::new());
        app.set_viewport(600.0, 400.0, 1.0);
        app.set_editing_conventions(aqua_core::EditingConventions::Mac);
        test_support::editor::ui::mount(&mut app, aqua_ui::element::ui::Container::new().build());
        Self {
            app,
            markdown: Rc::new(RefCell::new(markdown)),
            scope,
            sources: Rc::new(Cell::new(0)),
            loaded: HashMap::new(),
            neighbour: None,
        }
    }

    fn show_neighbour(&mut self, order: u64, text: &str) {
        let source = SelectionSource {
            id: SelectionSourceId(u64::MAX),
            order: vec![order],
            text: text.into(),
            separator: "\n\n".into(),
            copies: Vec::new(),
        };
        self.app
            .register_selection_source_in(SelectionDocumentId(1), source.clone())
            .expect("the neighbouring message is registered");
        self.neighbour = Some(source);
    }

    fn allocate(&self) -> impl Fn() -> SelectionSourceId + Clone + 'static {
        let next = Rc::clone(&self.sources);
        move || {
            next.set(next.get() + 1);
            SelectionSourceId(next.get())
        }
    }

    fn show(&mut self, reply: &str, streaming: bool, rows: Range<usize>) {
        let source = BodySource::Text(reply);
        self.markdown
            .borrow_mut()
            .prepare_on_realization(
                &self.scope,
                reply_key(),
                "reply",
                &MarkdownEngine::new(),
                if streaming {
                    BodyText::Streaming(source)
                } else {
                    BodyText::Settled(source)
                },
                1,
            )
            .expect("prepared reply");
        let (owners, scope, allocate) = (
            Rc::clone(&self.markdown),
            self.scope.clone(),
            self.allocate(),
        );
        let reply = reply.to_owned();
        let neighbour = self.neighbour.clone();
        let mut shown: Vec<_> = rows.map(Some).collect();
        if let Some(neighbour) = &neighbour {
            let first = neighbour.order < vec![1];
            shown.insert(if first { 0 } else { shown.len() }, None);
        }
        let list = aqua_ui::collection::List::new()
            .items(shown)
            .key(|row| row.unwrap_or(usize::MAX))
            .try_batched_row(move |row| {
                let Some(row) = row else {
                    let source = neighbour.as_ref().expect("a neighbouring message is shown");
                    let slice = SourceSlice {
                        source: source.id,
                        range: 0..source.text.len(),
                    };
                    return Ok(aqua_ui::collection::BatchedCollectionRow {
                        element: aqua_ui::element::ui::Text::builder()
                            .arg(source.text.to_string())
                            .selection_source_in(SelectionDocumentId(1), slice)
                            .build(),
                        batches: Vec::new(),
                    });
                };
                let theme = ArtisanTheme::resolved();
                let services = HeatmapServices::new(theme);
                let mut markdown = owners.borrow_mut();
                let code = markdown
                    .code_services(&scope, &reply_key(), &theme, true, true, Rc::new(|_| {}))
                    .expect("the reply is prepared");
                Ok(markdown
                    .prepare_projected_row_with_geometry(
                        &scope,
                        &MarkdownRender {
                            key: reply_key(),
                            id: "reply",
                            source: BodySource::Text(&reply),
                            theme: &theme,
                            tone: BodyTone::Foreground,
                            order: &[1],
                            glyph: Rc::new(|_, _, _| {
                                aqua_ui::element::ui::Container::new().build()
                            }),
                            invalidate: Rc::new(|| {}),
                            on_link: Rc::new(|_| {}),
                            on_color: Rc::new(|_| {}),
                            reference_scope: None,
                            heatmap: &services,
                            images: &[],
                        },
                        *row,
                        Some(&code),
                        None,
                        allocate.clone(),
                    )
                    .expect("a shown paragraph")
                    .row)
            })
            .virtualize()
            .style(aqua_ui::style::Style::new().height(aqua_ui::style::Length::Px(400.0)))
            .build();
        self.app.refresh(vec![list]).expect("the reply is shown");
        self.frame();
    }

    fn frame(&mut self) {
        self.app.build_frame().expect("the reply is laid out");
        let allocate = self.allocate();
        self.markdown
            .borrow_mut()
            .settle_selection(
                &mut self.app,
                &ArtisanTheme::resolved(),
                &allocate,
                &self.loaded,
                &|source| {
                    self.neighbour
                        .as_ref()
                        .filter(|neighbour| neighbour.id == source)
                        .map(|neighbour| neighbour.order.clone())
                },
            )
            .expect("the reply's text is registered");
    }

    fn select(&mut self, start: &str, range: Range<usize>) {
        let shown = text_on_screen(&self.app, start);
        assert!(self.app.select_text(shown, range));
        self.frame();
    }

    fn select_all(&mut self) {
        use aqua_core::{InputEvent, Key, KeyEvent, Modifiers};
        self.app.handle_input(&InputEvent::KeyDown(KeyEvent {
            key: Key::Char('a'),
            modifiers: Modifiers::LOGO,
            repeat: false,
        }));
        self.frame();
    }

    fn scroll_to(&mut self, y: f32) {
        let list = self
            .app
            .tree()
            .traverse()
            .into_iter()
            .find(|node| {
                matches!(
                    self.app.tree().get(*node).map(|record| &record.kind),
                    Some(aqua_ui::tree::NodeKind::Scroll(_))
                )
            })
            .expect("the transcript scrolls");
        self.app
            .tree_mut()
            .scroll_to(list, aqua_core::Point::new(0.0, y));
        self.frame();
    }

    fn pointer(&self, start: &str) -> aqua_core::PointerEvent {
        let rect = self
            .app
            .tree()
            .visual_rect(text_on_screen(&self.app, start))
            .expect("the paragraph is laid out");
        aqua_core::PointerEvent {
            position: aqua_core::Point::new(rect.x, rect.y + rect.h / 2.0),
            detail: aqua_core::PointerDetail::NOT_REPORTED,
            contact: 0,
            kind: aqua_core::PointerKind::Mouse,
            buttons: 1,
        }
    }

    fn copied(&self) -> Option<String> {
        self.app.selected_text()
    }
}

#[test]
fn selecting_a_whole_reply_copies_what_was_never_on_screen() {
    let paragraphs = paragraphs(60);
    let reply = format!(
        "```rust\nfn first() {{\n}}\n```\n\n{}\n\n```artisan-stats\n{{\"tiles\":[{{\"label\":\"Rows\",\"value\":\"60\"}}]}}\n```",
        paragraphs.join("\n\n")
    );
    let mut transcript = Transcript::new();
    transcript.show(&reply, false, 31..32);
    transcript.select("Paragraph 30", 0..9);
    assert_eq!(transcript.copied().as_deref(), Some("Paragraph"));
    transcript.select_all();
    assert_eq!(
        transcript.copied(),
        Some(format!("fn first() {{\n}}\n\n{}", paragraphs.join("\n\n")))
    );
}

#[test]
fn selecting_a_word_leaves_the_rest_of_a_long_reply_unregistered() {
    let mut transcript = Transcript::new();
    transcript.show(&paragraphs(4_000).join("\n\n"), false, 2_000..2_001);
    transcript.select("Paragraph 2000", 0..9);
    assert_eq!(transcript.copied().as_deref(), Some("Paragraph"));
    assert!(
        transcript.sources.get() <= 4,
        "{} sources for one shown paragraph",
        transcript.sources.get()
    );
    transcript.select_all();
    assert!(
        transcript.sources.get() <= 4,
        "{} sources for one shown paragraph of a whole selected reply",
        transcript.sources.get()
    );
}

#[test]
fn a_reply_that_grew_while_its_end_was_off_screen_is_copied_whole() {
    let mut partial = paragraphs(40);
    partial.push("Paragraph 40 of the".to_owned());
    let whole = paragraphs(60);
    let mut transcript = Transcript::new();
    transcript.show(&partial.join("\n\n"), true, 40..41);
    transcript.show(&partial.join("\n\n"), true, 5..6);
    transcript.show(&whole.join("\n\n"), false, 6..7);
    transcript.select("Paragraph 6", 0..9);
    transcript.select_all();
    assert_eq!(transcript.copied(), Some(whole.join("\n\n")));
}

#[test]
fn a_reply_that_finished_without_a_redraw_is_copied_whole() {
    let mut partial = paragraphs(40);
    partial.push("Paragraph 40 of the".to_owned());
    let whole = paragraphs(41);
    let mut transcript = Transcript::new();
    transcript.show(&partial.join("\n\n"), true, 40..41);
    transcript.show(&partial.join("\n\n"), true, 5..6);
    transcript.loaded.insert(
        reply_key(),
        LoadedBody {
            source: Arc::new(ShapedSource::new(&whole.join("\n\n"), None).expect("a shaped reply")),
            streaming: false,
        },
    );
    transcript.select("Paragraph 5", 0..9);
    transcript.select_all();
    assert_eq!(transcript.copied(), Some(whole.join("\n\n")));
}

#[test]
fn a_selected_reply_stays_whole_while_it_scrolls_and_grows() {
    let mut reply = paragraphs(200);
    let mut transcript = Transcript::new();
    transcript.show(&reply.join("\n\n"), true, 0..200);
    transcript.select("Paragraph 1 ", 0..9);
    transcript.select_all();
    for y in [900.0, 5_000.0, 2_000.0, 0.0] {
        transcript.scroll_to(y);
        assert_eq!(
            transcript.copied(),
            Some(reply.join("\n\n")),
            "scrolled to {y}"
        );
    }
    reply.extend(paragraphs(3));
    transcript.loaded.insert(
        reply_key(),
        LoadedBody {
            source: Arc::new(ShapedSource::new(&reply.join("\n\n"), None).expect("a shaped reply")),
            streaming: false,
        },
    );
    transcript.frame();
    assert_eq!(transcript.copied(), Some(reply.join("\n\n")));
}

#[test]
fn dragging_past_paragraphs_that_were_jumped_over_copies_them_but_nothing_beyond() {
    use aqua_core::{InputEvent, PointerButton};
    let reply = paragraphs(200);
    let mut transcript = Transcript::new();
    transcript.show(&reply.join("\n\n"), false, 0..200);
    let from = transcript.pointer("Paragraph 3 ");
    transcript
        .app
        .handle_input(&InputEvent::PointerDown(from, PointerButton::Primary));
    transcript.scroll_to(4_000.0);
    let focus = (3..200)
        .rev()
        .find(|row| {
            let start = format!("Paragraph {row} ");
            transcript.app.tree().traverse().into_iter().any(|node| {
                matches!(
                    transcript.app.tree().get(node).map(|record| &record.kind),
                    Some(aqua_ui::tree::NodeKind::Text(text)) if text.text().starts_with(&start)
                ) && transcript
                    .app
                    .tree()
                    .visual_rect(node)
                    .is_some_and(|rect| rect.y > 40.0 && rect.bottom() < 340.0)
            })
        })
        .expect("a later paragraph is on screen");
    assert!(focus > 60);
    let to = transcript.pointer(&format!("Paragraph {focus} "));
    transcript.app.handle_input(&InputEvent::PointerMove(to));
    transcript.frame();
    assert_eq!(
        transcript.copied(),
        Some(format!("{}\n\n", reply[3..focus].join("\n\n")))
    );
}

#[test]
fn a_selection_that_ends_in_another_message_copies_only_the_unseen_paragraphs_between() {
    use aqua_core::{InputEvent, PointerButton};
    let reply = paragraphs(60);
    for (order, copied) in [
        (0, format!("Neighbour\n\n{}\n\n", reply[..30].join("\n\n"))),
        (2, format!("{}\n\n", reply[30..].join("\n\n"))),
    ] {
        let mut transcript = Transcript::new();
        transcript.show_neighbour(order, "Neighbour");
        transcript.show(&reply.join("\n\n"), false, 30..31);
        let mut ends = ["Neighbour", "Paragraph 30"];
        if order == 2 {
            ends.reverse();
        }
        let [from, to] = ends.map(|end| transcript.pointer(end));
        transcript
            .app
            .handle_input(&InputEvent::PointerDown(from, PointerButton::Primary));
        transcript.app.handle_input(&InputEvent::PointerMove(to));
        transcript.frame();
        assert_eq!(transcript.copied(), Some(copied));
    }
}

#[test]
fn a_selected_paragraph_that_was_never_on_screen_is_copied_as_it_ends() {
    let mut partial = paragraphs(40);
    partial.push("Paragraph 40 of the".to_owned());
    let whole = paragraphs(41);
    let mut transcript = Transcript::new();
    transcript.show(&partial.join("\n\n"), true, 5..6);
    transcript.select("Paragraph 5", 0..9);
    transcript.select_all();
    assert!(
        transcript
            .copied()
            .is_some_and(|text| text.ends_with("Paragraph 40 of"))
    );
    transcript.loaded.insert(
        reply_key(),
        LoadedBody {
            source: Arc::new(ShapedSource::new(&whole.join("\n\n"), None).expect("a shaped reply")),
            streaming: false,
        },
    );
    transcript.frame();
    assert_eq!(transcript.copied(), Some(whole.join("\n\n")));
}

fn reply_with_diagrams() -> (Vec<String>, String) {
    let mut paragraphs = paragraphs(6);
    paragraphs[3] = "```mermaid\ngraph TD\n  A --> B\n```".to_owned();
    paragraphs[4] = "```mermaid\nnothing that can be drawn\n```".to_owned();
    let mut copied = paragraphs.clone();
    copied[4] = "nothing that can be drawn".to_owned();
    copied.remove(3);
    let copied = format!(
        "{}\n{}\n\n{}",
        copied[..3].join("\n\n"),
        copied[3],
        copied[4]
    );
    (paragraphs, copied)
}

#[test]
fn a_diagram_that_cannot_be_drawn_is_copied_as_its_source_before_it_was_ever_shown() {
    let (paragraphs, copied) = reply_with_diagrams();
    let mut transcript = Transcript::new();
    transcript.show(&paragraphs.join("\n\n"), false, 0..1);
    transcript.select("Paragraph 0", 0..9);
    transcript.select_all();
    assert_eq!(transcript.copied(), Some(copied));
}

#[test]
fn a_diagram_that_fails_after_it_scrolled_away_is_copied_as_its_source() {
    let (paragraphs, copied) = reply_with_diagrams();
    let reply = paragraphs.join("\n\n");
    let mut transcript = Transcript::new();
    transcript.show(&reply, false, 4..5);
    transcript.show(&reply, false, 0..1);
    transcript.select("Paragraph 0", 0..9);
    transcript.select_all();
    test_support::wait::wait_until("the diagram fails", Duration::from_secs(10), || {
        if transcript.markdown.borrow().drain_media() {
            transcript.frame();
        }
        transcript.copied().as_ref() == Some(&copied)
    });
}
