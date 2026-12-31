use super::frames::Part;
use super::*;
use crate::ui::markdown::presenter::BodyServices;
use crate::ui::markdown::presenter::RevealSlot;
use crate::ui::markdown::presenter::SelectionPlace;
use crate::ui::markdown::presenter::{MarkdownPresenter, PresenterError, StoredProjectedMarkdown};
use crate::ui::markdown::visual::BodyContext;
use crate::ui::markdown::visual::BodyTone;
use crate::ui::text::slice::slice;
use artisan_api::{SourceIndexHeader, SourceLeafDescriptor};
use std::sync::Arc;

fn page(source: &ContentRef, metadata: &ContentRef) -> SourceIndexRange {
    SourceIndexRange {
        index: SourceIndexHeader {
            format: SourceIndexFormat::Markdown,
            source: source.clone(),
            metadata: metadata.clone(),
            version: artisan_api::SOURCE_INDEX_VERSION,
            leaves: 2,
        },
        start: 0,
        end: 2,
        leaves: vec![
            SourceLeafDescriptor {
                ordinal: 0,
                source_start: 0,
                source_end: 2,
                metadata_start: 0,
                metadata_end: 1,
            },
            SourceLeafDescriptor {
                ordinal: 1,
                source_start: 2,
                source_end: source.bytes,
                metadata_start: 1,
                metadata_end: metadata.bytes,
            },
        ],
    }
}

type PreparedLeaf = (
    artisan_markdown_index::LeafContext,
    bool,
    IndexedLeafContent,
    Arc<str>,
);

fn parts((leaf_context, table_continues, content, source): PreparedLeaf) -> Box<PreparedParts> {
    Box::new(PreparedParts {
        context: leaf_context,
        table_continues,
        content,
        mentions: LeafMentions::Plain,
        source,
    })
}

fn deliver(owner: &mut StoredOwner, completion: Completion) -> Vec<StoredUpdate> {
    runtime::runtime()
        .block_on(owner.delivery.sender().send(completion))
        .unwrap();
    owner.drain()
}

fn loaded_source(
    provider: ScopedSourceProvider,
    page: SourceIndexRange,
) -> (StoredOwner, StoredSource) {
    let mut owner = StoredOwner::default();
    let (reference, format) = (page.index.source.clone(), page.index.format);
    assert!(matches!(
        owner.ensure("row", provider.clone(), reference.clone(), format),
        StoredPreparation::Pending
    ));
    let revision = owner.indices[0].revision;
    deliver(
        &mut owner,
        Completion::Index {
            owner: "row".into(),
            revision,
            offset: None,
            result: Ok(page),
        },
    );
    let StoredPreparation::Ready(source) = owner.ensure("row", provider, reference, format) else {
        panic!("expected a loaded page")
    };
    (owner, source)
}

fn two_leaf_source(provider: ScopedSourceProvider) -> (StoredOwner, StoredSource) {
    loaded_source(
        provider,
        page(&ContentRef::from_text("abc"), &ContentRef::from_text("{}")),
    )
}

fn working(owner: &mut StoredOwner, source: &StoredSource, key: &str, ordinal: usize) -> u64 {
    let descriptor = owner.descriptor(source, ordinal).unwrap().clone();
    let generation = owner.next_generation();
    owner.leaves.insert(
        key.into(),
        LeafEntry {
            kind: LeafKind::Plain,
            source: source.clone(),
            descriptor,
            generation,
            phase: LeafPhase::Working {
                _task: Task::spawn(std::future::pending()),
            },
        },
    );
    generation
}

fn finished(key: &str, generation: u64, result: PreparedLeaf) -> Completion {
    Completion::Prepared {
        key: key.into(),
        generation,
        vocabulary: None,
        result: Ok(parts(result)),
    }
}

fn prepared(
    owner: &mut StoredOwner,
    source: &StoredSource,
    key: &str,
    ordinal: usize,
    result: PreparedLeaf,
) -> LeafPreparation {
    let generation = working(owner, source, key, ordinal);
    deliver(owner, finished(key, generation, result));
    owner.leaf(key, source, ordinal)
}

fn answer(
    owner: &mut StoredOwner,
    frame: u64,
    part: Part,
    whole: &str,
    range: Range<usize>,
) -> Vec<StoredUpdate> {
    let revision = owner.indices[0].revision;
    let reference = ContentRef::from_text(whole);
    deliver(
        owner,
        Completion::Range(Arrival {
            owner: "row".into(),
            revision,
            frame,
            part,
            result: Ok(ContentRange {
                id: reference.id,
                total: reference.bytes,
                start: range.start as u64,
                end: range.end as u64,
                text: slice(whole, range).to_owned(),
            }),
        }),
    )
}

fn render_leaf(
    presenter: &MarkdownPresenter,
    owner: &StoredOwner,
    ordinal: usize,
    slot_start: usize,
) -> Result<StoredProjectedMarkdown, PresenterError> {
    let glyph: crate::ui::rich::kit::GlyphFactory =
        Rc::new(|_, _, _| aqua_ui::element::ui::Container::new().build());
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    presenter.render_stored_leaf(
        owner,
        "row",
        ordinal,
        RevealSlot {
            start: slot_start,
            last: true,
        },
        BodyContext {
            theme: crate::ui::theme::ArtisanTheme::for_mode(crate::ui::theme::ThemeMode::Dark),
            tone: BodyTone::Foreground,
            on_link: None,
            on_color: None,
            scope: None,
            images: &[],
        },
        BodyServices {
            glyph: &glyph,
            invalidate: &invalidate,
            charts: None,
            code: None,
        },
    )
}

#[test]
fn descriptor_page_rejects_identity_offsets_and_metadata_corruption() {
    let source = ContentRef::from_text("αx");
    let metadata = ContentRef::from_text("{}");
    let valid = page(&source, &metadata);
    validate_page(&source, SourceIndexFormat::Markdown, None, &valid).unwrap();
    let mut corrupted = valid.clone();
    corrupted.leaves[1].ordinal = 0;
    assert!(validate_page(&source, SourceIndexFormat::Markdown, None, &corrupted).is_err());
    let mut corrupted = valid.clone();
    corrupted.leaves[0].metadata_end = metadata.bytes + 1;
    assert!(validate_page(&source, SourceIndexFormat::Markdown, None, &corrupted).is_err());
    assert!(validate_page(&source, SourceIndexFormat::Literal, None, &valid).is_err());
    assert!(validate_page(&source, SourceIndexFormat::Markdown, Some(1), &valid).is_err());
}

#[test]
fn exact_range_accepts_utf8_overlap_and_rejects_nonprogress_or_split_boundary() {
    let full = "abcβ🙂end";
    let reference = ContentRef::from_text(full);
    let mut collector = RangeCollector::new(reference.clone(), 3..full.len() - 3).unwrap();
    assert_eq!(collector.next_request(), Some((3, 6)));
    collector
        .push(&ContentRange {
            id: reference.id.clone(),
            total: reference.bytes,
            start: 2,
            end: 5,
            text: slice(full, 2..5).to_owned(),
        })
        .unwrap();
    collector
        .push(&ContentRange {
            id: reference.id.clone(),
            total: reference.bytes,
            start: 5,
            end: 9,
            text: slice(full, 5..9).to_owned(),
        })
        .unwrap();
    assert_eq!(collector.finish().unwrap(), "β🙂");
    let mut incomplete = RangeCollector::new(reference.clone(), 3..9).unwrap();
    assert!(
        incomplete
            .push(&ContentRange {
                id: reference.id.clone(),
                total: reference.bytes,
                start: 3,
                end: 3,
                text: String::new()
            })
            .is_err()
    );
    let mut split = RangeCollector::new(reference.clone(), 4..9).unwrap();
    assert!(
        split
            .push(&ContentRange {
                id: reference.id.clone(),
                total: reference.bytes,
                start: 3,
                end: 5,
                text: "β".to_owned()
            })
            .is_err()
    );
}

fn owner_fixture() -> (
    (tempfile::TempDir, test_support::net::SilentListener),
    editor_core::Core,
    editor_core::HostConfig,
    ScopedSourceProvider,
) {
    use editor_core::{ForgeClient, HostConfig, HostId, HostKind};
    let directory = tempfile::tempdir().unwrap();
    let forge = test_support::net::SilentListener::bind();
    let mut core = test_support::editor::core::test_core(directory.path());
    let config = HostConfig {
        id: HostId("stored".into()),
        name: "stored".into(),
        address: forge.address().to_string(),
        fingerprint: "0".repeat(64).into(),
        kind: HostKind::Remote,
    };
    let client = ForgeClient::new(
        &config.address,
        &config.fingerprint,
        &core.identities().unwrap().classical,
    )
    .unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    let provider = core
        .source_provider(&config.id, core.host(&config.id).unwrap().instance())
        .unwrap();
    ((directory, forge), core, config, provider)
}

fn long_page(
    source: &ContentRef,
    metadata: &ContentRef,
    leaves: u64,
    range: Range<u64>,
) -> SourceIndexRange {
    SourceIndexRange {
        index: SourceIndexHeader {
            format: SourceIndexFormat::Markdown,
            source: source.clone(),
            metadata: metadata.clone(),
            version: artisan_api::SOURCE_INDEX_VERSION,
            leaves,
        },
        start: range.start,
        end: range.end,
        leaves: range
            .map(|ordinal| SourceLeafDescriptor {
                ordinal,
                source_start: 0,
                source_end: source.bytes,
                metadata_start: 0,
                metadata_end: metadata.bytes,
            })
            .collect(),
    }
}

fn hold_fetch(owner: &mut StoredOwner, start: u64) {
    owner.indices[0].fetches = vec![PageFetch {
        start,
        state: FetchState::Loading {
            _task: Task::spawn(std::future::pending()),
        },
    }];
}

fn deliver_page(
    owner: &mut StoredOwner,
    revision: u64,
    offset: u64,
    result: Result<SourceIndexRange, String>,
) -> Vec<StoredUpdate> {
    deliver(
        owner,
        Completion::Index {
            owner: "row".into(),
            revision,
            offset: Some(offset),
            result,
        },
    )
}

#[test]
fn a_failed_page_reports_its_offset_and_cause_until_retried() {
    let (_directory, mut core, config, provider) = owner_fixture();
    let source = ContentRef::from_text("abc");
    let metadata = ContentRef::from_text("{}");
    let (mut owner, tail) = loaded_source(provider, long_page(&source, &metadata, 130, 66..130));
    assert_eq!(tail.block_count(), 130);
    assert!(matches!(
        owner.page(&tail, 129),
        PagePreparation::Ready(descriptor) if descriptor.ordinal == 129
    ));
    assert_eq!(owner.page(&tail, 10), PagePreparation::Pending);
    hold_fetch(&mut owner, 0);
    let failed = PagePreparation::Failed {
        offset: 0,
        cause: "connection refused".to_owned(),
    };
    assert!(
        !deliver_page(
            &mut owner,
            tail.revision(),
            0,
            Err("connection refused".into())
        )
        .is_empty()
    );
    assert_eq!(owner.page(&tail, 10), failed);
    assert_eq!(owner.page(&tail, 63), failed);
    assert!(matches!(
        owner.page(&tail, 70),
        PagePreparation::Ready(descriptor) if descriptor.ordinal == 70
    ));
    assert!(!owner.retry_page("row", 64));
    assert!(owner.retry_page("row", 0));
    assert_eq!(owner.page(&tail, 10), PagePreparation::Pending);
    assert!(!owner.retry_page("row", 0));
    hold_fetch(&mut owner, 0);
    let first = long_page(&source, &metadata, 130, 0..64);
    assert_eq!(
        deliver_page(&mut owner, tail.revision() + 1, 0, Ok(first.clone())),
        <[StoredUpdate; 0]>::default()
    );
    assert_eq!(owner.page(&tail, 10), PagePreparation::Pending);
    assert!(!deliver_page(&mut owner, tail.revision(), 0, Ok(first)).is_empty());
    assert!(matches!(
        owner.page(&tail, 10),
        PagePreparation::Ready(descriptor) if descriptor.ordinal == 10
    ));
    let client = editor_core::ForgeClient::new(
        &config.address,
        &config.fingerprint,
        &core.identities().unwrap().classical,
    )
    .unwrap();
    core.remove_host(&config.id).unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    owner.drain();
    assert!(owner.indices.is_empty());
    assert!(!owner.source_is_current(&tail));
}

#[test]
fn only_the_awaited_preparation_is_published_and_a_leaf_lives_while_it_is_near_or_shown() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let (mut owner, source) = two_leaf_source(provider);
    let generation = working(&mut owner, &source, "leaf", 0);
    let result = || {
        (
            artisan_markdown_index::LeafContext::default(),
            false,
            IndexedLeafContent::Block(super::super::Block::Html {
                source: "abc".into(),
            }),
            Arc::<str>::from("abc"),
        )
    };
    let stale = deliver(&mut owner, finished("leaf", generation - 1, result()));
    assert_eq!(stale, <[StoredUpdate; 0]>::default());
    assert!(matches!(
        owner.leaf("leaf", &source, 0),
        LeafPreparation::Pending
    ));
    assert_eq!(
        deliver(&mut owner, finished("leaf", generation, result())),
        vec![StoredUpdate::Leaf {
            key: "leaf".into(),
            ordinal: 0
        }]
    );
    let LeafPreparation::Ready(held) = owner.leaf("leaf", &source, 0) else {
        panic!("expected published leaf")
    };
    let proof = held.proof().clone();
    owner.retire_outside(&source.owner, &(1..2));
    assert!(owner.leaf_is_current(&proof));
    drop(held);
    owner.drain();
    owner.retire_outside(&source.owner, &(0..2));
    assert!(owner.leaf_is_current(&proof));
    owner.retire_outside(&source.owner, &(1..2));
    assert!(!owner.leaf_is_current(&proof));
    assert!(owner.leaves.is_empty());
}

#[test]
fn an_empty_leaf_is_prepared_from_its_metadata_alone() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let record = artisan_markdown_index::LeafRecord::literal(0..0);
    let metadata = serde_json::to_string(&record).unwrap();
    let metadata_ref = ContentRef::from_text(&metadata);
    let page = SourceIndexRange {
        index: SourceIndexHeader {
            format: SourceIndexFormat::Markdown,
            source: ContentRef::from_text(""),
            metadata: metadata_ref.clone(),
            version: artisan_api::SOURCE_INDEX_VERSION,
            leaves: 1,
        },
        start: 0,
        end: 1,
        leaves: vec![SourceLeafDescriptor {
            ordinal: 0,
            source_start: 0,
            source_end: 0,
            metadata_start: 0,
            metadata_end: metadata_ref.bytes,
        }],
    };
    let (mut owner, source) = loaded_source(provider, page);
    assert!(matches!(
        owner.leaf("empty", &source, 0),
        LeafPreparation::Pending
    ));
    answer(&mut owner, 0, Part::Metadata, &metadata, 0..metadata.len());
    assert!(matches!(
        owner.leaves["empty"].phase,
        LeafPhase::Working { .. }
    ));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario walking a stored leaf from retention through revoked proof"
)]
fn stored_presenter_retains_leaf_batch_and_rejects_revoked_proof() {
    use crate::ui::markdown::{Block, Span};
    use crate::ui::theme::{ArtisanTheme, ThemeMode};
    use aqua_text::document::{SelectionDocumentId, SelectionSourceId};
    use std::rc::Rc;
    let (_directory, _core, _config, provider) = owner_fixture();
    let (mut owner, source) = two_leaf_source(provider);
    let context = artisan_markdown_index::LeafContext {
        lists: vec![artisan_markdown_index::ListLevel {
            source_start: 0,
            number: None,
            task: None,
            first: true,
        }],
        ..Default::default()
    };
    let result = (
        context,
        false,
        IndexedLeafContent::Block(Block::Paragraph {
            spans: vec![Span::Text("abc".into())],
            range: 0..3,
        }),
        Arc::<str>::from("abc"),
    );
    let LeafPreparation::Ready(leaf) = prepared(&mut owner, &source, "leaf", 0, result) else {
        panic!("expected leaf")
    };
    let mut presenter = MarkdownPresenter::default();
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    presenter
        .prepare_stored_leaf(
            &owner,
            "row",
            0,
            leaf,
            theme,
            SelectionPlace {
                document: SelectionDocumentId(9),
                order: &[7],
            },
            |part| SelectionSourceId(100 + part as u64),
        )
        .unwrap();
    let render =
        |presenter: &MarkdownPresenter, owner: &StoredOwner| render_leaf(presenter, owner, 0, 0);
    let first = render(&presenter, &owner).unwrap();
    let second = render(&presenter, &owner).unwrap();
    assert!(Arc::ptr_eq(&first.selection_batch, &second.selection_batch));
    let selected = &first.selection_batch.sources()[0];
    assert_eq!(selected.id, SelectionSourceId(100));
    assert_eq!(selected.order, [7, 0]);
    assert_eq!(selected.separator.as_ref(), "\n");
    assert_eq!(first.geometry.text[0].text.as_ref(), "abc");
    let reveal = Rc::new(crate::ui::markdown::reveal::PreparedReveal::default());
    let now = std::time::Instant::now();
    reveal.begin_frame(now, true, true, false, false);
    presenter.set_projected_reveal("row", 0, Some(Rc::clone(&reveal)));
    let initial = render(&presenter, &owner).unwrap();
    assert!(Arc::ptr_eq(
        &first.selection_batch,
        &initial.selection_batch
    ));
    assert!(owner.leaf_is_current(&initial.proof));
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(move |_| initial.element).unwrap();
    app.set_viewport(400.0, 200.0, 1.0);
    app.build_frame().unwrap();
    let ranges = |app: &aqua::UiApp| {
        app.tree()
            .traverse()
            .into_iter()
            .find_map(|id| {
                let node = app.tree().get(id)?;
                match &node.kind {
                    aqua_ui::tree::NodeKind::Text(text) if text.text() == "abc" => {
                        Some(Arc::clone(&text.text_opacity))
                    }
                    aqua_ui::tree::NodeKind::Box(_)
                    | aqua_ui::tree::NodeKind::Text(_)
                    | aqua_ui::tree::NodeKind::Media(_)
                    | aqua_ui::tree::NodeKind::Scroll(_)
                    | aqua_ui::tree::NodeKind::Canvas(_)
                    | aqua_ui::tree::NodeKind::Viewport3D(_) => None,
                }
            })
            .unwrap()
    };
    let initial_ranges = ranges(&app);
    assert_eq!(initial_ranges.len(), 3);
    for (index, range) in initial_ranges.iter().enumerate() {
        assert_eq!(range.bytes, index..index + 1);
        assert!(range.opacity > 0.0 && range.opacity < 1.0);
    }
    reveal.begin_frame(
        now + std::time::Duration::from_millis(60),
        false,
        true,
        false,
        false,
    );
    let started = render(&presenter, &owner).unwrap();
    assert!(Arc::ptr_eq(
        &first.selection_batch,
        &started.selection_batch
    ));
    assert!(owner.leaf_is_current(&started.proof));
    app.refresh(vec![started.element]).unwrap();
    app.build_frame().unwrap();
    let active = ranges(&app);
    assert_eq!(active.len(), initial_ranges.len());
    for (current, initial) in active.iter().zip(initial_ranges.iter()) {
        assert_eq!(current.bytes, initial.bytes);
        assert!(current.opacity > initial.opacity && current.opacity < 1.0);
    }
    assert!(
        active
            .windows(2)
            .all(|pair| pair[0].opacity > pair[1].opacity)
    );
    reveal.begin_frame(
        now + std::time::Duration::from_millis(300),
        false,
        true,
        false,
        false,
    );
    let progressed = render(&presenter, &owner).unwrap();
    assert!(Arc::ptr_eq(
        &first.selection_batch,
        &progressed.selection_batch
    ));
    assert!(owner.leaf_is_current(&progressed.proof));
    app.refresh(vec![progressed.element]).unwrap();
    app.build_frame().unwrap();
    assert!(
        ranges(&app).is_empty(),
        "settled stored text must release its completed fade ranges"
    );
    let table = IndexedLeafContent::TableRow {
        header: false,
        alignments: vec![
            super::super::TableAlignment::Left,
            super::super::TableAlignment::Right,
        ],
        cells: vec![
            super::super::TableCell {
                spans: vec![Span::Text("left".into())],
            },
            super::super::TableCell {
                spans: vec![Span::Text("right".into())],
            },
        ],
    };
    let result = (
        artisan_markdown_index::LeafContext::default(),
        false,
        table,
        Arc::<str>::from("c"),
    );
    let LeafPreparation::Ready(table) = prepared(&mut owner, &source, "table", 1, result) else {
        panic!("expected table")
    };
    presenter
        .prepare_stored_leaf(
            &owner,
            "row",
            1,
            table,
            theme,
            SelectionPlace {
                document: SelectionDocumentId(9),
                order: &[7],
            },
            |part| SelectionSourceId(200 + part as u64),
        )
        .unwrap();
    let table_row = render_leaf(&presenter, &owner, 1, 10).unwrap();
    let table_sources = table_row.selection_batch.sources();
    assert_eq!(
        table_sources
            .iter()
            .map(|source| source.id)
            .collect::<Vec<_>>(),
        [SelectionSourceId(200), SelectionSourceId(201)]
    );
    assert_eq!(table_sources[0].order, [7, 1, 0]);
    assert_eq!(table_sources[1].order, [7, 1, 1]);
    assert_eq!(table_sources[0].separator.as_ref(), "\n");
    assert_eq!(table_sources[1].separator.as_ref(), "\t");
    assert_eq!(
        table_row
            .geometry
            .text
            .iter()
            .map(|text| text.slot)
            .collect::<Vec<_>>(),
        [10, 11]
    );
    presenter.release_stored_leaf("row", 1);
    render_leaf(&presenter, &owner, 1, 10).expect_err("a released leaf no longer renders");
    owner.release("row");
    render(&presenter, &owner).expect_err("a released row no longer renders");
}

fn tampered_record(token: &serde_json::Value) -> artisan_markdown_index::LeafRecord {
    let mut record =
        serde_json::to_value(artisan_markdown_index::LeafRecord::literal(0..1)).unwrap();
    record["leaf"]["events"] = serde_json::json!([
        { "token": token, "range": { "start": 0, "end": 2 } }
    ]);
    serde_json::from_value(record).unwrap()
}

#[test]
fn stored_metadata_with_an_event_beyond_its_leaf_is_rejected_instead_of_aborting() {
    for token in [
        serde_json::json!({ "Structural": { "Html": "<" } }),
        serde_json::json!({ "Html": { "Range": { "start": 0, "end": 1 } } }),
    ] {
        let result = normalize_leaf(&tampered_record(&token).view(), 0, "<");
        assert!(
            matches!(
                result,
                Err(crate::ui::markdown::MarkdownIndexError::Replay(_))
            ),
            "{result:?}"
        );
    }
}

#[test]
fn a_stored_message_leaf_marks_its_mentions_from_the_start_of_the_leaf() {
    let filler = "Plain words that pad the message past the inline limit.\n\n".repeat(400);
    let source = format!("{filler}$review the last part\n\n`$review` stays code");
    assert!(source.len() > 16 * 1024);
    let index = artisan_markdown_index::MarkdownIndex::build(&source).expect("index");
    let titles: [&str; 0] = [];
    let vocabulary = Arc::new(artisan_mentions::MessageVocabulary::new(
        &["review"],
        &titles,
    ));
    let last = index.len();
    let marked = |ordinal: usize| {
        let record = index.record(ordinal).expect("record");
        let range = record.leaf.source_range();
        let fetched = slice(&source, range.clone());
        normalize_message_leaf(&record.view(), range.start, fetched, &vocabulary, 0)
            .expect("stored leaf")
            .mentions
            .len()
    };
    assert_eq!(marked(last - 2), 1);
    assert_eq!(marked(last - 1), 0);
}

#[test]
fn stored_metadata_closing_a_tag_it_never_opened_is_a_typed_error() {
    let source = "[a](b) $review";
    let index = artisan_markdown_index::MarkdownIndex::build(source).expect("index");
    let mut record = serde_json::to_value(index.record(0).expect("record")).unwrap();
    let events = record["leaf"]["events"].as_array_mut().expect("events");
    let opened = events
        .iter()
        .position(|event| {
            let text = event.to_string();
            text.contains("Start") && text.contains("Link")
        })
        .expect("a link start");
    events.remove(opened);
    let record: artisan_markdown_index::LeafRecord = serde_json::from_value(record).unwrap();
    let vocabulary = vocabulary(&["review"]);
    let result = normalize_message_leaf(&record.view(), 0, source, &vocabulary, 0);
    assert!(
        matches!(
            result,
            Err(crate::ui::markdown::MarkdownIndexError::UnbalancedEvents { .. })
        ),
        "{:?}",
        result.err()
    );
}

struct MessageSource {
    images: usize,
    owner: StoredOwner,
    source: StoredSource,
    text: String,
    metadata: String,
    answered: u64,
}

fn indexed(text: &str) -> (SourceIndexRange, String) {
    let index = artisan_markdown_index::MarkdownIndex::build(text).expect("index");
    let mut metadata = String::new();
    let mut descriptors = Vec::new();
    for ordinal in 0..index.len() {
        let record = index.record(ordinal).expect("record");
        let json = serde_json::to_string(&record).unwrap();
        let range = record.leaf.source_range();
        descriptors.push(SourceLeafDescriptor {
            ordinal: ordinal as u64,
            source_start: range.start as u64,
            source_end: range.end as u64,
            metadata_start: metadata.len() as u64,
            metadata_end: (metadata.len() + json.len()) as u64,
        });
        metadata.push_str(&json);
    }
    let page = SourceIndexRange {
        index: SourceIndexHeader {
            format: SourceIndexFormat::Markdown,
            source: ContentRef::from_text(text),
            metadata: ContentRef::from_text(&metadata),
            version: artisan_api::SOURCE_INDEX_VERSION,
            leaves: descriptors.len() as u64,
        },
        start: 0,
        end: descriptors.len() as u64,
        leaves: descriptors,
    };
    (page, metadata)
}

fn message_source(provider: ScopedSourceProvider, text: &str) -> MessageSource {
    let (page, metadata) = indexed(text);
    let (owner, source) = loaded_source(provider, page);
    MessageSource {
        images: 0,
        owner,
        source,
        text: text.to_owned(),
        metadata,
        answered: 0,
    }
}

impl MessageSource {
    fn waiting(&mut self, ordinal: usize, vocabulary: &Arc<artisan_mentions::MessageVocabulary>) {
        assert!(self.shown(ordinal, vocabulary).is_none());
        if matches!(phase_of(self, ordinal), LeafPhase::Fetching) {
            self.answer_frame();
        }
        assert!(matches!(phase_of(self, ordinal), LeafPhase::Working { .. }));
    }

    fn answer_frame(&mut self) {
        let frame = self.answered;
        self.answered += 1;
        let pages = |text: &str| {
            (0..text.len())
                .step_by(RANGE_BYTES as usize)
                .map(|start| start..text.len().min(start + RANGE_BYTES as usize))
                .collect::<Vec<_>>()
        };
        for range in pages(&self.metadata) {
            answer(
                &mut self.owner,
                frame,
                Part::Metadata,
                &self.metadata,
                range,
            );
        }
        for range in pages(&self.text) {
            answer(&mut self.owner, frame, Part::Source, &self.text, range);
        }
    }

    fn shown(
        &mut self,
        ordinal: usize,
        vocabulary: &Arc<artisan_mentions::MessageVocabulary>,
    ) -> Option<Rc<StoredLeaf>> {
        let source = self.source.clone();
        match self.owner.message_leaf(
            &format!("leaf:{ordinal}"),
            &source,
            ordinal,
            vocabulary,
            self.images,
        ) {
            LeafPreparation::Ready(leaf) => Some(leaf),
            LeafPreparation::Pending => None,
            LeafPreparation::Failed(error) => panic!("leaf {ordinal} failed: {error}"),
        }
    }

    fn drain_until(&mut self, what: &str, mut done: impl FnMut(&[StoredUpdate]) -> bool) {
        let mut seen = Vec::new();
        test_support::wait::wait_until(what, test_support::wait::LIVENESS, || {
            seen.extend(self.owner.drain());
            done(&seen)
        });
    }
}

#[test]
fn replacing_a_stored_paragraph_builds_the_next_frame_without_losing_selection() {
    use aqua_text::document::{SelectionDocumentId, SelectionSourceId};
    use aqua_ui::collection::{BatchedCollectionRow, List};
    use std::cell::RefCell;

    let (_directory, _core, _config, provider) = owner_fixture();
    let state = Rc::new(RefCell::new((
        message_source(provider, "A paragraph the reader scrolled back to."),
        MarkdownPresenter::default(),
    )));
    let vocabulary = vocabulary(&[]);
    let reload = || {
        let (stored, presenter) = &mut *state.borrow_mut();
        stored.owner.leaves.clear();
        stored.waiting(0, &vocabulary);
        stored.drain_until("the paragraph to load", |updates| {
            updates
                .iter()
                .any(|update| matches!(update, StoredUpdate::Leaf { .. }))
        });
        let leaf = stored.shown(0, &vocabulary).expect("ready paragraph");
        presenter
            .prepare_stored_leaf(
                &stored.owner,
                "row",
                0,
                leaf,
                crate::ui::theme::ArtisanTheme::for_mode(crate::ui::theme::ThemeMode::Dark),
                SelectionPlace {
                    document: SelectionDocumentId(9),
                    order: &[7],
                },
                |part| SelectionSourceId(100 + part as u64),
            )
            .unwrap();
        let state = Rc::clone(&state);
        List::new()
            .items(0..1usize)
            .key(|index| *index)
            .try_batched_row(move |_| {
                let (stored, presenter) = &*state.borrow();
                let row = render_leaf(presenter, &stored.owner, 0, 0).unwrap();
                Ok(BatchedCollectionRow {
                    element: row.element,
                    batches: vec![row.selection_batch],
                })
            })
            .virtualize()
            .build()
    };
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    let first = reload();
    app.mount(move |_| first).unwrap();
    app.set_viewport(400.0, 200.0, 1.0);
    app.build_frame().unwrap();
    let text = app
        .tree()
        .traverse()
        .into_iter()
        .find(|&id| {
            matches!(
                &app.tree().get(id).unwrap().kind,
                aqua_ui::tree::NodeKind::Text(text) if text.text().starts_with("A paragraph")
            )
        })
        .expect("visible paragraph");
    assert!(app.select_text(text, 2..11));
    assert_eq!(app.selected_text().as_deref(), Some("paragraph"));
    app.refresh(vec![reload()]).unwrap();
    app.build_frame().unwrap();
    assert_eq!(app.selected_text().as_deref(), Some("paragraph"));
}

fn chips(leaf: &StoredLeaf) -> usize {
    fn count(spans: &[super::super::Span]) -> usize {
        spans
            .iter()
            .map(|span| match span {
                super::super::Span::MentionLead { .. } => 1,
                super::super::Span::Emphasis(inner) | super::super::Span::Strong(inner) => {
                    count(inner)
                }
                super::super::Span::Link { label, .. }
                | super::super::Span::Image { label, .. } => count(label),
                super::super::Span::MentionTail { .. }
                | super::super::Span::Text(_)
                | super::super::Span::Html(_)
                | super::super::Span::Code(_)
                | super::super::Span::Command(_) => 0,
            })
            .sum()
    }
    match leaf.content() {
        IndexedLeafContent::Block(super::super::Block::Paragraph { spans, .. }) => count(spans),
        IndexedLeafContent::Block(_) => 0,
        IndexedLeafContent::TableRow { cells, .. } => {
            cells.iter().map(|cell| count(&cell.spans)).sum()
        }
    }
}

fn vocabulary(skills: &[&str]) -> Arc<artisan_mentions::MessageVocabulary> {
    Arc::new(artisan_mentions::MessageVocabulary::new(skills, &[""; 0]))
}

fn remarked(updates: &[StoredUpdate], ordinal: usize) -> bool {
    updates.iter().any(|update| {
        *update
            == StoredUpdate::Remarked {
                key: format!("leaf:{ordinal}"),
                ordinal,
            }
    })
}

#[test]
fn stored_messages_keep_their_image_positions_when_the_available_skills_change() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let mut stored = message_source(
        provider,
        "Look at these.\n\nCompare [Image 2] with [Image 1] and run $review. Ignore [Image 3].",
    );
    stored.images = 2;
    let before = vocabulary(&[]);
    stored.waiting(1, &before);
    stored.drain_until("the stored images to be marked", |updates| {
        updates
            .iter()
            .any(|update| matches!(update, StoredUpdate::Leaf { ordinal: 1, .. }))
    });
    let original = stored.shown(1, &before).expect("the paragraph with images");
    assert_eq!(chips(&original), 2);
    let after = vocabulary(&["review"]);
    stored.owner.revise_mentions(&after);
    stored.drain_until("the skill to be added beside the images", |updates| {
        remarked(updates, 1)
    });
    let revised = stored.shown(1, &after).expect("the marked paragraph");
    assert_eq!(chips(&revised), 3);
    assert_eq!(original.source(), revised.source());
    stored.images = 1;
    assert!(stored.shown(1, &after).is_none());
}

#[test]
fn a_vocabulary_change_keeps_showing_stored_leaves_until_the_chip_is_ready() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let mut stored = message_source(provider, "run $review now\n\nnothing here");
    let before = vocabulary(&[]);
    stored.waiting(0, &before);
    stored.waiting(1, &before);
    stored.drain_until("both leaves to be prepared", |updates| {
        updates
            .iter()
            .filter(|update| matches!(update, StoredUpdate::Leaf { .. }))
            .count()
            == 2
    });
    let old = stored.shown(0, &before).expect("ready leaf");
    let other = stored.shown(1, &before).expect("ready leaf");
    assert_eq!(chips(&old), 0);

    let after = vocabulary(&["review"]);
    stored.owner.revise_mentions(&after);
    let shown = stored
        .shown(0, &after)
        .expect("still shown while it is marked again");
    assert!(Rc::ptr_eq(&shown, &old));
    assert!(Rc::ptr_eq(
        &stored.shown(1, &after).expect("untouched leaf"),
        &other
    ));
    drop(shown);

    stored.drain_until("the mentioned leaf to be marked", |updates| {
        remarked(updates, 0)
    });
    let marked = stored.shown(0, &after).expect("marked leaf");
    assert_eq!(chips(&marked), 1);
    assert_eq!(marked.proof().generation, old.proof().generation);
    assert!(Rc::ptr_eq(
        &stored.shown(1, &after).expect("untouched leaf"),
        &other
    ));
}

#[test]
fn a_vocabulary_change_while_a_leaf_prepares_publishes_only_the_latest_marks() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let mut stored = message_source(provider, "run $review now\n\nnothing here");
    let before = vocabulary(&[]);
    stored.waiting(0, &before);
    stored.waiting(1, &before);
    let generation = |stored: &MessageSource, ordinal: usize| {
        stored.owner.leaves[&format!("leaf:{ordinal}")].generation
    };
    let generations = [generation(&stored, 0), generation(&stored, 1)];
    let after = vocabulary(&["review"]);
    stored.owner.revise_mentions(&after);
    stored.drain_until("both leaves to be prepared", |updates| {
        updates
            .iter()
            .filter(|update| matches!(update, StoredUpdate::Leaf { .. }))
            .count()
            == 2
    });
    assert_eq!(
        [generation(&stored, 0), generation(&stored, 1)],
        generations
    );
    assert_eq!(chips(&stored.shown(0, &after).expect("ready")), 1);

    let (_second_directory, _second_core, _second_config, second) = owner_fixture();
    let mut working = message_source(second, "run $review now");
    working.waiting(0, &before);
    working.owner.revise_mentions(&after);
    let first = test_support::wait::wait_for(
        "the leaf to be published",
        test_support::wait::LIVENESS,
        || {
            working.owner.drain();
            working.shown(0, &after)
        },
    );
    assert_eq!(
        chips(&first),
        1,
        "the obsolete unmarked leaf was never shown"
    );
}

#[test]
fn a_chip_added_then_removed_while_it_is_marked_never_appears() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let mut stored = message_source(provider, "run $review now");
    let before = vocabulary(&[]);
    stored.waiting(0, &before);
    stored.drain_until("the leaf to be prepared", |updates| !updates.is_empty());
    let old = stored.shown(0, &before).expect("ready leaf");

    stored.owner.revise_mentions(&vocabulary(&["review"]));
    assert!(matches!(phase_of(&stored, 0), LeafPhase::Remarking { .. }));
    let removed = vocabulary(&[]);
    stored.owner.revise_mentions(&removed);
    test_support::wait::wait_until(
        "the obsolete marking to settle",
        test_support::wait::LIVENESS,
        || {
            assert!(
                !remarked(&stored.owner.drain(), 0),
                "the obsolete chip was published"
            );
            matches!(phase_of(&stored, 0), LeafPhase::Ready(_))
        },
    );
    let shown = stored.shown(0, &removed).expect("still shown");
    assert!(Rc::ptr_eq(&shown, &old));
    assert_eq!(chips(&shown), 0);
}

fn phase_of(stored: &MessageSource, ordinal: usize) -> &LeafPhase {
    &stored.owner.leaves[&format!("leaf:{ordinal}")].phase
}

const CHIPS: usize = 20;

fn many_chips() -> String {
    vec!["$review"; CHIPS].join(" ")
}

fn two_leaves() -> String {
    format!("{}\n\n{}", many_chips(), "plain words ".repeat(1_000))
}

#[test]
fn marking_and_unmarking_do_not_wait_for_other_visible_leaves() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let mut stored = message_source(provider, &two_leaves());
    let plain = vocabulary(&[]);
    stored.waiting(0, &plain);
    stored.waiting(1, &plain);
    stored.drain_until("both leaves to be prepared", |updates| updates.len() == 2);
    let old = stored.shown(0, &plain).expect("ready leaf");
    let held = stored.shown(1, &plain).expect("ready sibling");
    let after = vocabulary(&["review"]);
    stored.owner.revise_mentions(&after);
    stored.drain_until("the new marks to appear", |updates| remarked(updates, 0));
    let marked = stored.shown(0, &after).expect("marked leaf");
    assert_eq!(chips(&marked), CHIPS);
    assert_eq!(chips(&old), 0);
    stored.owner.revise_mentions(&plain);
    stored.drain_until("the marks to disappear", |updates| remarked(updates, 0));
    assert_eq!(chips(&stored.shown(0, &plain).expect("plain again")), 0);
    assert!(Rc::ptr_eq(
        &held,
        &stored.shown(1, &plain).expect("sibling is still mounted")
    ));
}

#[test]
fn large_code_fence_is_prepared_and_keeps_its_last_line() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let text = format!("```csv\n{}last,123\n```", "entry,456\n".repeat(80_000));
    let mut stored = message_source(provider, &text);
    let plain = vocabulary(&[]);
    stored.waiting(0, &plain);
    stored.drain_until("code to be prepared", |updates| !updates.is_empty());
    let leaf = stored.shown(0, &plain).expect("ready code");
    let IndexedLeafContent::Block(super::super::Block::Code(code)) = leaf.content() else {
        panic!("expected code");
    };
    assert!(code.source.trim_end().ends_with("last,123"));
}

#[test]
fn a_worker_with_outdated_marks_rechecks_the_current_vocabulary() {
    let text = many_chips();
    let chipped = vocabulary(&["review"]);
    let plain = vocabulary(&[]);
    let (_directory, _core, _config, provider) = owner_fixture();
    let mut stored = message_source(provider, &text);
    stored.waiting(0, &chipped);
    stored.owner.revise_mentions(&plain);
    let leaf = test_support::wait::wait_for(
        "the leaf to be prepared with the current vocabulary",
        test_support::wait::LIVENESS,
        || {
            stored.owner.drain();
            stored.shown(0, &plain)
        },
    );
    assert_eq!(chips(&leaf), 0);
}

#[test]
fn one_frame_brings_every_paragraph_of_a_screen() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let text = "A paragraph of a stored reply that fills a line.\n\n".repeat(60);
    let mut stored = message_source(provider, &text);
    let plain = vocabulary(&[]);
    for ordinal in 0..60 {
        assert!(stored.shown(ordinal, &plain).is_none());
    }
    stored.answer_frame();
    stored.drain_until("the whole screen to arrive", |updates| updates.len() == 60);
    for ordinal in 0..60 {
        assert!(stored.shown(ordinal, &plain).is_some());
    }
}

#[test]
fn scrolling_away_lets_go_of_everything_but_the_rows_still_shown() {
    let (_directory, _core, _config, provider) = owner_fixture();
    let source = ContentRef::from_text("abc");
    let metadata = ContentRef::from_text("{}");
    let (mut owner, body) = loaded_source(provider, long_page(&source, &metadata, 192, 128..192));
    let revision = body.revision();
    for start in [0, 64] {
        assert_eq!(owner.page(&body, start), PagePreparation::Pending);
        let page = long_page(&source, &metadata, 192, start as u64..start as u64 + 64);
        deliver_page(&mut owner, revision, start as u64, Ok(page));
    }
    let content = || {
        (
            artisan_markdown_index::LeafContext::default(),
            false,
            IndexedLeafContent::Block(super::super::Block::Html {
                source: "abc".into(),
            }),
            Arc::<str>::from("abc"),
        )
    };
    let LeafPreparation::Ready(selected) = prepared(&mut owner, &body, "selected", 3, content())
    else {
        panic!("expected a prepared leaf")
    };
    assert!(matches!(
        prepared(&mut owner, &body, "passed", 70, content()),
        LeafPreparation::Ready(_)
    ));
    owner.retire_outside("row", &(150..180));
    assert!(owner.leaf_is_current(selected.proof()));
    assert!(!owner.leaves.contains_key("passed"));
    assert!(owner.descriptor(&body, 3).is_some());
    assert!(owner.descriptor(&body, 160).is_some());
    assert!(owner.descriptor(&body, 70).is_none());
}

fn serve_range(stub: &mut test_support::editor::core::StubbedHost, whole: &str) {
    let reference = ContentRef::from_text(whole);
    let request = stub.take("GET", &format!("/content/{}", reference.id));
    let asked = |name: &str| {
        request
            .query()
            .into_iter()
            .flat_map(|query| query.split('&'))
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or_else(|| panic!("the range request names its {name}"))
    };
    let start = asked("offset");
    let end = whole.len().min(start + asked("limit"));
    request.respond(ContentRange {
        id: reference.id,
        total: reference.bytes,
        start: start as u64,
        end: end as u64,
        text: slice(whole, start..end).to_owned(),
    });
}

#[test]
fn the_shown_end_of_a_long_reply_costs_one_request_for_its_metadata_and_one_for_its_text() {
    use test_support::wait::{LIVENESS, wait_until};
    let text = "A paragraph of a stored reply that fills most of a line.\n\n".repeat(265);
    assert!(text.len() > 15 * 1024);
    let (mut page, metadata) = indexed(&text);
    let mut stub = test_support::editor::core::StubbedHost::start(
        test_support::editor::forge::empty_state(),
        <_>::default(),
    );
    let provider = stub
        .core
        .source_provider(&stub.host, stub.host().instance())
        .unwrap();
    let reference = page.index.source.clone();
    let mut owner = StoredOwner::default();
    assert!(matches!(
        owner.ensure(
            "row",
            provider,
            reference.clone(),
            SourceIndexFormat::Markdown
        ),
        StoredPreparation::Pending
    ));
    let count = page.leaves.len();
    page.leaves.drain(..count - PAGE_LEAVES);
    page.start = (count - PAGE_LEAVES) as u64;
    stub.take("GET", &format!("/content/{}/index", reference.id))
        .respond(&page);
    wait_until("the index of the reply", LIVENESS, || {
        owner.drain();
        matches!(owner.current("row"), StoredPreparation::Ready(_))
    });
    let StoredPreparation::Ready(source) = owner.current("row") else {
        panic!("the index arrived")
    };
    let shown = |owner: &mut StoredOwner, ordinals: Range<usize>| {
        ordinals
            .filter_map(
                |ordinal| match owner.leaf(&format!("leaf:{ordinal}"), &source, ordinal) {
                    LeafPreparation::Ready(leaf) => Some(leaf),
                    LeafPreparation::Pending => None,
                    LeafPreparation::Failed(error) => panic!("leaf {ordinal} failed: {error}"),
                },
            )
            .collect::<Vec<_>>()
    };
    let visible = count - 12..count;
    assert!(shown(&mut owner, visible.clone()).is_empty());
    serve_range(&mut stub, &metadata);
    serve_range(&mut stub, &text);
    let mut mounted = Vec::new();
    wait_until("the shown end of the reply", LIVENESS, || {
        owner.drain();
        mounted = shown(&mut owner, visible.clone());
        mounted.len() == visible.len()
    });
    let above = count - PAGE_LEAVES..count - 12;
    wait_until("the paragraphs above it", LIVENESS, || {
        owner.drain();
        mounted.truncate(visible.len());
        mounted.extend(shown(&mut owner, above.clone()));
        mounted.len() == PAGE_LEAVES
    });
    stub.apply_published();
    for whole in [&metadata, &text] {
        let id = ContentRef::from_text(whole).id;
        assert!(!stub.forge.asked("GET", &format!("/content/{id}")));
    }
}
