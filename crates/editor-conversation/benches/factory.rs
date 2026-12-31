use aqua_text::document::SelectionDocumentId;
use artisan_api::{Collection, ErrorKind, Item, ItemId, ItemKind, Phase, Status, ThreadId};
use divan::Bencher;
use editor_conversation::controller::Conversation;
use editor_conversation::fold::{PlainSection, Row, Slot};
use editor_conversation::presentation::{MarkdownOwners, PresentationScope};
use editor_conversation::view::factory::RowFactory;
use editor_conversation::view::transcript::{
    TranscriptObservations, apply_heights, layout_batched_list,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::editor::rows::{realized, row_factory, row_model, services, source_ids};
use test_support::editor::ui::{mount, node_with_key};
use test_support::wait::{LIVENESS, wait_until};

const ERROR_PARTS: usize = 4_000;
const REPLY_PARAGRAPHS: usize = 400;
const ANSWER_BYTES: usize = 64 * 1024;

fn main() {
    divan::main();
}

fn item(id: &str, kind: ItemKind) -> Arc<Item> {
    Arc::new(Item {
        id: ItemId(id.into()),
        thread_id: ThreadId("thread".into()),
        position: 1,
        seq: 1,
        run_id: None,
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind,
    })
}

struct Rows {
    _stubbed: StubbedHost,
    _app: aqua::UiApp,
    factory: RowFactory,
    listed: Vec<Row>,
}

impl Rows {
    fn blocks_of(item: &Arc<Item>, slot: Slot, blocks: usize) -> Self {
        Self::of(
            item,
            (0..blocks)
                .map(|block| Row::Text {
                    id: item.id.clone(),
                    slot,
                    block,
                    run: None,
                })
                .collect(),
        )
    }

    fn of(item: &Arc<Item>, rows: Vec<Row>) -> Self {
        let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
        let mut conversation = Conversation::new(&stubbed.core);
        let host = stubbed.host.clone();
        conversation.open_thread(&mut stubbed.core, host, ThreadId("thread".into()));
        let scope = PresentationScope::capture(&conversation, &stubbed.core)
            .expect("bench: the thread opens on its own host");
        let realized_rows = rows
            .iter()
            .map(|row| realized(row_model(row.clone(), [Arc::clone(item)])))
            .collect();
        let (_, allocate) = source_ids(0);
        let mut app = test_support::editor::ui::ui_app(800.0, 600.0);
        let markdown = Rc::new(RefCell::new(MarkdownOwners::new(SelectionDocumentId(1))));
        markdown.borrow_mut().rebind(&mut app, Some(scope.clone()));
        let factory = row_factory(
            services(&stubbed.core, &scope),
            realized_rows,
            scope,
            markdown,
            true,
            allocate,
        );
        Self {
            _stubbed: stubbed,
            _app: app,
            factory,
            listed: rows,
        }
    }

    fn realize_all(&self) -> usize {
        self.listed
            .iter()
            .enumerate()
            .map_while(|(index, row)| self.factory.realize(index, &row.key()).ok())
            .count()
    }

    fn blocks(&self) -> usize {
        let realized = self.realize_all();
        assert!(realized > 1, "bench: the text spans several blocks");
        realized
    }
}

#[divan::bench(sample_count = 20)]
fn realize_every_block_of_a_long_inline_error(bencher: Bencher<'_, '_>) {
    let error = (0..ERROR_PARTS)
        .map(|part| format!("error[{part}]: the build broke"))
        .collect::<Vec<_>>()
        .join(" ");
    let failed = item(
        "error",
        ItemKind::Error {
            kind: ErrorKind::Execution,
            message: error.into(),
            retryable: false,
        },
    );
    let probe = Rows::blocks_of(&failed, Slot::Plain(PlainSection::Error), ERROR_PARTS);
    let rows = Rows::blocks_of(&failed, Slot::Plain(PlainSection::Error), probe.blocks());
    bencher.bench_local(|| rows.realize_all());
}

#[divan::bench(sample_count = 20)]
fn realize_every_block_of_a_long_reply(bencher: Bencher<'_, '_>) {
    let reply = (0..REPLY_PARAGRAPHS)
        .map(|paragraph| {
            format!(
                "Paragraph {paragraph} keeps **row {paragraph}** steady while `paint_{paragraph}` runs, so the reader never sees text move."
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let replied = item(
        "reply",
        ItemKind::AssistantMessage {
            text: reply.into(),
            phase: Phase::Final,
        },
    );
    let probe = Rows::blocks_of(&replied, Slot::Prose, REPLY_PARAGRAPHS);
    let rows = Rows::blocks_of(&replied, Slot::Prose, probe.blocks());
    bencher.bench_local(|| rows.realize_all());
}

#[divan::bench(sample_count = 20)]
fn realize_a_long_answer(bencher: Bencher<'_, '_>) {
    let answer = format!(
        "You answered: {}",
        "Use the atlas renderer and repaint only the damaged rows. ".repeat(ANSWER_BYTES / 58)
    );
    let answered = item(
        "answer",
        ItemKind::Question {
            blocking: true,
            questions: Collection::Inline(Vec::new()),
            answers: Some(Collection::Inline(Vec::new())),
            answer_text: Some(answer.into()),
        },
    );
    let rows = Rows::of(&answered, vec![Row::Prompt(answered.id.clone())]);
    assert_eq!(rows.realize_all(), 1, "bench: the answer realizes");
    bencher.bench_local(|| rows.realize_all());
}

fn page(paragraphs: usize) -> artisan_api::ItemsPage {
    let items = (1..=40).map(|position| {
        let text = (0..paragraphs)
            .map(|line| format!(
                "Paragraph {line} of answer {position} includes **bold text**, `code samples` and an explanation of the fix."
            ))
            .collect::<Vec<_>>()
            .join("\n\n");
        assert!(text.len() <= artisan_api::INLINE_TEXT_BYTES, "bench: reply {position} must fit inline");
        test_support::items::item(
            format!("11111111-1111-1111-1111-{position:012}"),
            "thread",
            position,
            test_support::items::assistant_reply(text),
        )
    }).collect();
    artisan_api::ItemsPage {
        items,
        runs: Vec::new(),
        work: Vec::new(),
        more: false,
    }
}

#[divan::bench(args = [1, 10, 100, 160], sample_count = 100, sample_size = 1)]
fn refresh_transcript_by_paragraphs_per_reply(bencher: Bencher<'_, '_>, paragraphs: usize) {
    let mut stubbed = StubbedHost::start(empty_state(), axum::Router::new());
    let mut conversation = Conversation::new(&stubbed.core);
    conversation.open_thread(
        &mut stubbed.core,
        stubbed.host.clone(),
        ThreadId::from("thread"),
    );
    stubbed
        .forge
        .take("GET", "/threads/thread/transcript")
        .respond(page(paragraphs));
    wait_until("the transcript page", LIVENESS, || {
        conversation.drain(&mut stubbed.core);
        !conversation.rows.is_empty()
    });
    assert_eq!(
        conversation.rows.len(),
        40 * paragraphs,
        "bench: each paragraph has a row"
    );
    let core = &stubbed.core;
    let scope =
        PresentationScope::capture(&conversation, core).expect("the open thread has a scope");
    let fonts = aqua_text::SharedFonts::new();
    editor_ui::fonts::register_bundled_fonts(&fonts);
    let mut app = aqua::UiApp::new(fonts, aqua_text::SharedRuns::new());
    app.set_viewport(800.0, 600.0, 1.0);
    let (_, allocate) = source_ids(0);
    let markdown = Rc::new(RefCell::new(MarkdownOwners::new(SelectionDocumentId(1))));
    markdown.borrow_mut().rebind(&mut app, Some(scope.clone()));
    let settled = Rc::default();
    let reveals = Rc::default();
    let cache = Rc::default();
    let observations = TranscriptObservations::default();
    let mut frame = |first| {
        let factory = Rc::new(
            row_factory(
                services(core, &scope),
                Vec::new(),
                scope.clone(),
                Rc::clone(&markdown),
                true,
                Rc::clone(&allocate),
            )
            .with_settled(Rc::clone(&settled), 1)
            .with_row_cache(Rc::clone(&cache))
            .with_lazy_rows(&conversation, core, None)
            .expect("the conversation has a snapshot")
            .with_reveals(&conversation, core, Rc::clone(&reveals), false)
            .expect("the thread is current")
            .with_observations(observations.clone()),
        );
        let revisions = Rc::clone(&factory);
        let list = layout_batched_list(
            &conversation,
            24.0,
            factory.layout_callback(),
            Rc::new(move |index, key| revisions.revision(index, key)),
            factory
                .viewport_callback(&conversation)
                .expect("the viewport is observed"),
            factory.initial_heights(&conversation, 1.0),
        );
        if first {
            mount(&mut app, list);
        } else {
            app.refresh(vec![list]).expect("refresh the transcript");
            app.layout().expect("lay out the transcript");
        }
        app.build_frame().expect("paint the transcript");
        factory.sync_reveals(&mut app, &mut conversation, core);
        let events = observations.drain();
        for event in events.viewports {
            let node = node_with_key(&app, "conversation-transcript");
            let clip = app
                .tree()
                .pre_transform_rect(node)
                .expect("the transcript has bounds");
            observations
                .observe_viewport(&mut conversation, core, &app, &scope, event.viewport, clip)
                .expect("the transcript is current");
        }
        apply_heights(&mut conversation, events.heights);
        factory.publish_projections(&mut conversation, core);
        factory.after_layout(&mut app);
        observations.on_screen(&app, &conversation).len()
    };
    for warmup in 0..8 {
        assert!(frame(warmup == 0) > 0, "bench: transcript rows are painted");
    }
    bencher.bench_local(|| frame(false));
}
