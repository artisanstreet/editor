use super::{CodeServices, HeatmapServices, MarkdownPresenter, PreparedLeaf};
use crate::ui::markdown::leaf::LeafBody;
use crate::ui::markdown::presenter::BodyServices;
use crate::ui::markdown::presenter::SelectionPlace;
use crate::ui::markdown::visual::BodyContext;
use crate::ui::markdown::visual::{BodyTone, LinkAction};
use crate::ui::markdown::{Block, IndexedLeafContent, MarkdownEngine};
use crate::ui::rich::actions::ShowCopyMenu;
use crate::ui::text::slice::slice;
use crate::ui::theme::{ArtisanTheme, ThemeMode};
use aqua_text::document::{SelectionDocumentId, SelectionSourceId};
use std::rc::Rc;

fn rendered_rows(source: &str) -> Vec<Result<(), String>> {
    let engine = MarkdownEngine::new();
    let mut presenter = MarkdownPresenter::default();
    presenter.prepare(&engine, source).expect("prepared");
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let services = HeatmapServices::new(*theme);
    (0..presenter.projected_count().expect("projected"))
        .map(|row| {
            let glyph: crate::ui::rich::kit::GlyphFactory =
                Rc::new(|_, _, _| aqua_ui::element::ui::Container::new().build());
            let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
            presenter
                .render_projected_with_code(
                    row,
                    "item",
                    BodyContext {
                        theme,
                        tone: BodyTone::Foreground,
                        on_link: None,
                        on_color: None,
                        scope: None,
                        images: &[],
                    },
                    SelectionPlace {
                        document: SelectionDocumentId(1),
                        order: &[1],
                    },
                    |row, index| SelectionSourceId((row * 1024 + index) as u64),
                    BodyServices {
                        glyph: &glyph,
                        invalidate: &invalidate,
                        charts: Some(&services),
                        code: None,
                    },
                )
                .map(drop)
                .map_err(|error| error.to_string())
        })
        .collect()
}

#[test]
fn a_rich_fence_inside_a_list_item_renders_like_one_outside_it() {
    let fence = "```artisan-heatmap\n{\"values\":[[1,2],[3,4]]}\n```";
    let nested = format!(
        "1. First step\n\n   {}\n2. Second step",
        fence.replace('\n', "\n   ")
    );
    let rows = rendered_rows(&nested);
    assert!(rows.len() >= 3, "{rows:?}");
    assert!(rows.iter().all(Result::is_ok), "{rows:?}");
    let twice = format!("{fence}\n\n{nested}");
    let rows = rendered_rows(&twice);
    assert!(rows.iter().all(Result::is_ok), "{rows:?}");
}

fn prepared_rows(presenter: &MarkdownPresenter) -> Vec<u64> {
    let projected = presenter.projected.as_ref().expect("projected");
    projected.shape.signatures().iter().copied().collect()
}

fn leaves(presenter: &MarkdownPresenter) -> Vec<Rc<PreparedLeaf>> {
    (0..presenter.projected_count().expect("projected"))
        .map(|row| presenter.leaf(row).expect("prepared leaf"))
        .collect()
}

fn rich_kinds(presenter: &MarkdownPresenter) -> Vec<Option<(String, bool)>> {
    leaves(presenter)
        .iter()
        .map(|leaf| match (&leaf.body, &leaf.content) {
            (LeafBody::Rich(_), Some(IndexedLeafContent::Block(Block::Code(fence)))) => {
                Some((fence.source.to_string(), fence.closed))
            }
            _ => None,
        })
        .collect()
}

fn rich_identities(presenter: &MarkdownPresenter) -> Vec<u64> {
    leaves(presenter)
        .iter()
        .filter_map(|leaf| match &leaf.body {
            LeafBody::Rich(rich) => Some(rich.identity.id),
            LeafBody::Flow | LeafBody::Code { .. } | LeafBody::Diagram { .. } => None,
        })
        .collect()
}

#[test]
fn a_rewritten_reply_is_prepared_from_scratch() {
    let engine = MarkdownEngine::new();
    let mut rewritten = MarkdownPresenter::default();
    for source in [
        "First.\n\n- one\n- two\n",
        "Other.\n\n- one\n- two\n",
        "Other.\n\n- one\n- two\n\n  three\n",
    ] {
        rewritten.prepare(&engine, source).expect("prepared");
        let mut whole = MarkdownPresenter::default();
        whole.prepare(&engine, source).expect("prepared");
        assert_eq!(
            prepared_rows(&rewritten),
            prepared_rows(&whole),
            "{source:?}"
        );
    }
}

#[test]
fn a_reply_prepared_delta_by_delta_matches_one_prepared_whole() {
    let reply = "# Report\n\nThe heatmap below is **hot**.\n\n```artisan-heatmap\n{\"values\":[[1,2],[3,4]]}\n```\n\n- one\n- two with `code`\n\n```rust\nfn main() {\n\n    paint();\n}\n```\n\nBetween fences.\n\n```artisan-stats\n{\"tiles\":[{\"label\":\"Stale\",\"value\":\"Regenerate it.\"}]}\n```\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\nDone.\n";
    let engine = MarkdownEngine::new();
    let mut streamed = MarkdownPresenter::default();
    let mut identities = Vec::new();
    for end in (1..=reply.len()).filter(|end| reply.is_char_boundary(*end)) {
        let source = slice(reply, ..end);
        streamed.prepare(&engine, source).expect("streamed prepare");
        let mut whole = MarkdownPresenter::default();
        whole.prepare(&engine, source).expect("whole prepare");
        assert_eq!(
            prepared_rows(&streamed),
            prepared_rows(&whole),
            "rows after {end} bytes"
        );
        assert_eq!(
            rich_kinds(&streamed),
            rich_kinds(&whole),
            "rich fences after {end} bytes"
        );
        let current = rich_identities(&streamed);
        if end > reply.find("Between").expect("marker") {
            assert_eq!(
                current.first(),
                identities.first(),
                "a closed rich fence keeps its identity while the reply streams"
            );
        }
        identities = current;
    }
    assert_eq!(identities.len(), 2);
    assert_eq!(
        rendered_rows(reply).len(),
        streamed.projected_count().expect("projected")
    );
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let rich_only = "Intro.\n\n```artisan-heatmap\n{\"values\":[[1,2],[3,4]]}\n```\n\n- a\n\n```artisan-stats\n{\"tiles\":[{\"label\":\"Stale\",\"value\":\"Regenerate it.\"}]}\n```\n\nDone.\n";
    let mut streamed = MarkdownPresenter::default();
    for end in (1..=rich_only.len()).step_by(7).chain([rich_only.len()]) {
        streamed
            .prepare(&engine, slice(rich_only, ..end))
            .expect("streamed prepare");
    }
    streamed.prepare_document().expect("whole document");
    let glyph: crate::ui::rich::kit::GlyphFactory =
        Rc::new(|_, _, _| aqua_ui::element::ui::Container::new().build());
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    streamed
        .render(
            "item",
            BodyContext {
                theme,
                tone: BodyTone::Foreground,
                on_link: None,
                on_color: None,
                scope: None,
                images: &[],
            },
            SelectionPlace {
                document: SelectionDocumentId(1),
                order: &[1],
            },
            |index| SelectionSourceId(index as u64),
            BodyServices {
                glyph: &glyph,
                invalidate: &invalidate,
                charts: Some(&HeatmapServices::new(*theme)),
                code: None,
            },
        )
        .unwrap();
}

fn visible_text(presenter: &MarkdownPresenter) -> String {
    let result = presenter
        .render_projected(
            0,
            BodyContext {
                theme: ArtisanTheme::for_mode(ThemeMode::Dark),
                tone: BodyTone::Foreground,
                on_link: None,
                on_color: None,
                scope: None,
                images: &[],
            },
            SelectionPlace {
                document: SelectionDocumentId(1),
                order: &[1],
            },
            |row, index| SelectionSourceId((row * 1024 + index) as u64),
        )
        .expect("projected text");
    result
        .selection_batch
        .sources()
        .iter()
        .map(|source| source.text.as_ref())
        .collect()
}

#[test]
fn a_live_paragraph_never_takes_back_a_painted_word_or_shows_half_a_delimiter() {
    let engine = MarkdownEngine::new();
    for (source, expected) in [
        (
            "A **strong word** followed by `code`.",
            "A strong word followed by code.",
        ),
        (
            "Try __a nested *span*__ before leaving.",
            "Try a nested span before leaving.",
        ),
        (
            "A second\nline **wraps** cleanly.",
            "A second\nline wraps cleanly.",
        ),
        ("Read café naïve déjà vu.", "Read café naïve déjà vu."),
        ("Cost 2 * 3 and snake_case.", "Cost 2 * 3 and snake_case."),
        ("Write `**literal**` safely.", "Write **literal** safely."),
    ] {
        let mut presenter = MarkdownPresenter::default();
        let mut previous = String::new();
        for (at, character) in source.char_indices() {
            let prefix = slice(source, ..at + character.len_utf8());
            presenter
                .prepare_streaming(&engine, prefix)
                .expect("live prefix");
            let current = visible_text(&presenter);
            assert!(
                current.starts_with(&previous) && expected.starts_with(&current),
                "{prefix:?}: {previous:?} -> {current:?}"
            );
            previous = current;
        }
        assert_eq!(previous, expected);
    }
}

#[test]
fn finishing_with_unchanged_bytes_restores_literal_unmatched_syntax_and_the_final_word() {
    let engine = MarkdownEngine::new();
    let mut presenter = MarkdownPresenter::default();
    for source in ["Keep **this", "Keep [this", "Keep `this", "Keep this"] {
        presenter
            .prepare_streaming(&engine, source)
            .expect("streaming");
        assert_eq!(visible_text(&presenter).trim_end(), "Keep");
        presenter.prepare(&engine, source).expect("finished");
        assert_eq!(visible_text(&presenter), source);
    }
}

#[test]
fn retired_fences_remain_code_through_streaming_and_do_not_hide_the_next_chart() {
    let engine = MarkdownEngine::new();
    let mut presenter = MarkdownPresenter::default();
    for kind in ["compare", "concentration", "distribution", "funnel"] {
        let open = format!("```artisan-{kind}\n{{\"values\":[[1]]}}");
        presenter.prepare(&engine, &open).expect("partial fence");
        assert!(rich_kinds(&presenter).iter().all(Option::is_none));
        let complete = format!("{open}\n```\n\n```artisan-heatmap\n{{\"values\":[[2]]}}\n```");
        presenter
            .prepare(&engine, &complete)
            .expect("complete fences");
        let charts: Vec<_> = rich_kinds(&presenter).into_iter().flatten().collect();
        assert!(
            matches!(charts.as_slice(), [(source, true)] if source.trim() == "{\"values\":[[2]]}")
        );
    }
}

const MIXED: &str = "# Plan\n\nRead **the** `atlas.rs` and [the docs][docs], #ff8800.\n\n- one\n  - nested\n\n> quoted\n\n```rust\nfn main() {\n\n    run(\"hi\"); // note\n}\n```\n\n| a | b |\n| --- | ---: |\n| 1 | **2** |\n\n<div class=\"wide\">\nhtml\n</div>\n\n```mermaid\ngraph TD\n  A --> B\n```\n\n[docs]: https://example.com\n\nEnd.\n";

fn uncopied_code() -> CodeServices {
    CodeServices {
        copy: Rc::new(|_, _| aqua_ui::element::ui::Container::new().build()),
        copy_enabled: true,
    }
}

fn drawn_rows(
    presenter: &MarkdownPresenter,
    engine: &MarkdownEngine,
) -> Vec<super::ProjectedMarkdown> {
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let services = HeatmapServices::new(*theme);
    let code = uncopied_code();
    let on_link: Rc<dyn Fn(LinkAction)> = Rc::new(|_| {});
    let on_color: Rc<dyn Fn(ShowCopyMenu)> = Rc::new(|_| {});
    let glyph: crate::ui::rich::kit::GlyphFactory =
        Rc::new(|_, _, _| aqua_ui::element::ui::Container::new().build());
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let render = || {
        (0..presenter.projected_count().expect("projected"))
            .map(|row| {
                presenter
                    .render_projected_with_code(
                        row,
                        "item",
                        BodyContext {
                            on_link: Some(&on_link),
                            on_color: Some(&on_color),
                            ..BodyContext::plain(theme, BodyTone::Foreground)
                        },
                        SelectionPlace {
                            document: SelectionDocumentId(1),
                            order: &[1],
                        },
                        |row, index| SelectionSourceId((row * 1024 + index) as u64),
                        BodyServices {
                            glyph: &glyph,
                            invalidate: &invalidate,
                            charts: Some(&services),
                            code: Some(&code),
                        },
                    )
                    .expect("a rendered row")
            })
            .collect::<Vec<_>>()
    };
    let _shown = render();
    engine.settle();
    render()
}

fn painted(presenter: &MarkdownPresenter, engine: &MarkdownEngine) -> Vec<String> {
    let rows = drawn_rows(presenter, engine);
    let column = aqua_ui::element::ui::Container::column()
        .children(rows.into_iter().map(|row| row.element).collect::<Vec<_>>())
        .build();
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(move |_| column).expect("mounted");
    app.set_viewport(700.0, 2000.0, 1.0);
    app.build_frame().expect("laid out");
    let mut painted: Vec<String> = app
        .tree()
        .traverse()
        .into_iter()
        .filter_map(|id| {
            let node = app.tree().get(id)?;
            let aqua_ui::tree::NodeKind::Text(text) = &node.kind else {
                return None;
            };
            Some(format!(
                "{:?} {:?} {:?}",
                app.tree().rect(id),
                text.text(),
                text.shaping_spans()
            ))
        })
        .collect();
    painted.extend(
        app.scene_mut()
            .ordered()
            .map(|(_, item)| format!("{item:?}")),
    );
    painted
}

#[test]
fn a_reply_streamed_through_any_split_paints_exactly_like_one_prepared_whole() {
    let engine = MarkdownEngine::new();
    let mut whole = MarkdownPresenter::default();
    whole.prepare(&engine, MIXED).expect("whole");
    let expected = painted(&whole, &engine);
    assert!(expected.len() > 20, "{expected:?}");
    for split in (1..MIXED.len()).filter(|split| MIXED.is_char_boundary(*split)) {
        let mut streamed = MarkdownPresenter::default();
        streamed
            .prepare_streaming(&engine, slice(MIXED, ..split))
            .expect("streamed");
        let shown = leaves(&streamed);
        streamed.prepare(&engine, MIXED).expect("finished");
        let drawn = painted(&streamed, &engine);
        assert_eq!(drawn.len(), expected.len(), "split at byte {split}");
        for (drawn, expected) in drawn.iter().zip(&expected) {
            assert_eq!(drawn, expected, "split at byte {split}");
        }
        drop(shown);
    }
}

#[test]
fn drawing_one_row_of_a_long_reply_prepares_only_that_row() {
    let engine = MarkdownEngine::new();
    let mut presenter = MarkdownPresenter::default();
    let mut reply = format!(
        "```rust\n{}```\n\n{}",
        "fn unseen() {}\n".repeat(1_000),
        "A paragraph of a long reply.\n\n".repeat(3_999)
    );
    presenter
        .prepare_streaming(&engine, &reply)
        .expect("prepared");
    let prepared = |presenter: &MarkdownPresenter| {
        presenter
            .leaves
            .borrow()
            .keys()
            .copied()
            .collect::<Vec<_>>()
    };
    assert!(prepared(&presenter).is_empty());
    let place = SelectionPlace {
        document: SelectionDocumentId(1),
        order: &[1],
    };
    let draw = |presenter: &MarkdownPresenter, row: usize| {
        presenter
            .render_projected(
                row,
                BodyContext::plain(
                    ArtisanTheme::for_mode(ThemeMode::Dark),
                    BodyTone::Foreground,
                ),
                place,
                |row, index| SelectionSourceId((row * 1024 + index) as u64),
            )
            .expect("a drawn row")
    };
    let shown = draw(&presenter, 2_000);
    assert_eq!(prepared(&presenter), [2_000]);
    let visible = presenter.leaf(2_000).expect("prepared");
    reply.push_str("One more delta.");
    presenter
        .prepare_streaming(&engine, &reply)
        .expect("appended");
    assert!(
        Rc::ptr_eq(&visible, &presenter.leaf(2_000).expect("prepared")),
        "a delta at the end leaves a sealed row alone"
    );
    assert!(presenter.projected_is_current(2_000, &shown.source_range, &shown.proof));
    drop(draw(&presenter, 4_000));
    reply.push_str(" And another.");
    presenter
        .prepare_streaming(&engine, &reply)
        .expect("appended");
    drop(draw(&presenter, 4_000));
    assert_eq!(prepared(&presenter), [2_000, 4_000]);
}

#[test]
fn a_shown_row_keeps_its_registered_text_after_the_drawing_is_gone() {
    let engine = MarkdownEngine::new();
    let mut presenter = MarkdownPresenter::default();
    presenter
        .prepare(&engine, "One paragraph.")
        .expect("prepared");
    let draw = || {
        let drawn = presenter
            .render_projected(
                0,
                BodyContext::plain(
                    ArtisanTheme::for_mode(ThemeMode::Dark),
                    BodyTone::Foreground,
                ),
                SelectionPlace {
                    document: SelectionDocumentId(1),
                    order: &[1],
                },
                |row, index| SelectionSourceId((row * 1024 + index) as u64),
            )
            .expect("a drawn row");
        (drawn.selection_batch.identity(), drawn.lease)
    };
    let (first, lease) = draw();
    let (second, _) = draw();
    assert_eq!(first, second);
    drop(lease);
}

#[test]
fn code_is_readable_at_once_and_takes_its_colors_later_without_moving() {
    let engine = MarkdownEngine::new();
    let (release, held) = std::sync::mpsc::channel::<()>();
    engine
        .run(move || {
            held.recv().expect("the test releases the worker");
            std::future::ready(())
        })
        .expect("the worker runs");
    let mut arrivals = aqua::mailbox::Mailbox::new(std::num::NonZeroUsize::MIN);
    let mut presenter = MarkdownPresenter::waking(arrivals.sender());
    presenter
        .prepare(
            &engine,
            "```rust\nfn main() {\n\n    run(\"hi\"); // note\n}\n```",
        )
        .expect("prepared");
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let code = uncopied_code();
    let glyph: crate::ui::rich::kit::GlyphFactory =
        Rc::new(|_, _, _| aqua_ui::element::ui::Container::new().build());
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let render = |presenter: &MarkdownPresenter| {
        presenter
            .render_projected_with_code(
                0,
                "item",
                BodyContext::plain(theme, BodyTone::Foreground),
                SelectionPlace {
                    document: SelectionDocumentId(1),
                    order: &[1],
                },
                |row, index| SelectionSourceId((row * 1024 + index) as u64),
                BodyServices {
                    glyph: &glyph,
                    invalidate: &invalidate,
                    charts: None,
                    code: Some(&code),
                },
            )
            .expect("a rendered fence")
    };
    let shown = |element: aqua_ui::element::Element| {
        let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
        app.mount(move |_| element).expect("mounted");
        app.set_viewport(700.0, 900.0, 1.0);
        app.build_frame().expect("laid out");
        app.tree()
            .traverse()
            .into_iter()
            .filter_map(|id| {
                let node = app.tree().get(id)?;
                let aqua_ui::tree::NodeKind::Text(text) = &node.kind else {
                    return None;
                };
                Some((
                    (text.text().to_owned(), app.tree().rect(id)),
                    text.shaping_spans().len(),
                ))
            })
            .unzip::<_, _, Vec<_>, Vec<_>>()
    };
    let plain = render(&presenter);
    assert!(presenter.arrivals().is_empty());
    release.send(()).expect("the worker waits");
    engine.settle();
    assert_eq!(arrivals.drain().len(), 1);
    assert_eq!(presenter.arrivals(), [(0, 1)]);
    let colored = render(&presenter);
    assert!(std::sync::Arc::ptr_eq(
        &plain.selection_batch,
        &colored.selection_batch
    ));
    let (plain_texts, plain_spans) = shown(plain.element);
    let (colored_texts, colored_spans) = shown(colored.element);
    assert_eq!(plain_texts, colored_texts);
    assert!(plain_spans.iter().sum::<usize>() < colored_spans.iter().sum::<usize>());
    drop((plain.lease, colored.lease));
    assert!(presenter.arrivals().is_empty(), "the row left the screen");
    let (_, returned_spans) = shown(render(&presenter).element);
    assert_eq!(
        returned_spans, colored_spans,
        "code that scrolls back is coloured at once"
    );
}

#[test]
fn copying_part_of_an_html_block_copies_the_words_that_were_selected() {
    use aqua_ui::collection::{BatchedCollectionRow, List};
    let engine = MarkdownEngine::new();
    let mut presenter = MarkdownPresenter::default();
    let html = "<div class=\"averyveryverylongattributewithoutanybreaks\" data-path=\"src/ui/markdown/visual.rs\">\nkeep these words\n</div>";
    presenter.prepare(&engine, html).expect("prepared");
    let list = List::new()
        .items(0..1usize)
        .key(|index| *index)
        .try_batched_row(move |row| {
            let drawn = presenter
                .render_projected(
                    *row,
                    BodyContext::plain(
                        ArtisanTheme::for_mode(ThemeMode::Dark),
                        BodyTone::Foreground,
                    ),
                    SelectionPlace {
                        document: SelectionDocumentId(1),
                        order: &[1],
                    },
                    |row, index| SelectionSourceId((row * 1024 + index) as u64),
                )
                .expect("a rendered block");
            Ok(BatchedCollectionRow {
                element: drawn.element,
                batches: vec![drawn.selection_batch],
            })
        })
        .virtualize()
        .build();
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(move |_| list).expect("mounted");
    app.set_viewport(400.0, 300.0, 1.0);
    app.build_frame().expect("laid out");
    let (node, words, all) = app
        .tree()
        .traverse()
        .into_iter()
        .find_map(|id| {
            let node = app.tree().get(id)?;
            let aqua_ui::tree::NodeKind::Text(text) = &node.kind else {
                return None;
            };
            let start = text.text().find("these words")?;
            Some((id, start..start + "these words".len(), text.text().len()))
        })
        .expect("the block is shown");
    assert!(app.select_text(node, words));
    assert_eq!(app.selected_text().as_deref(), Some("these words"));
    assert!(app.select_text(node, 0..all));
    assert_eq!(app.selected_text().as_deref(), Some(html));
}
