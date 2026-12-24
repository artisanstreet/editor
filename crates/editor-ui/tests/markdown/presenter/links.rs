use super::*;
use crate::ui::markdown::MarkdownEngine;

fn destinations(presenter: &MarkdownPresenter) -> Vec<(MediaKind, String)> {
    (0..presenter.projected_count().unwrap())
        .flat_map(|row| {
            let leaf = presenter.leaf(row).unwrap();
            let mut links = Vec::new();
            if let Some(spans) = leaf.paragraph() {
                collect(spans, &mut links);
            }
            links
                .into_iter()
                .map(|link| (link.target.kind, link.target.source.to_owned()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn expected(links: &[(MediaKind, &str)]) -> Vec<(MediaKind, String)> {
    links
        .iter()
        .map(|(kind, source)| (*kind, (*source).to_owned()))
        .collect()
}

#[test]
fn streaming_links_become_media_only_when_closed_and_keep_the_url_query() {
    let mut presenter = MarkdownPresenter::default();
    let engine = MarkdownEngine::new();
    let partial = "Watch [the clip](https://example.org/motion.MP4?raw=1";
    presenter.prepare(&engine, partial).unwrap();
    assert!(destinations(&presenter).is_empty());
    let complete = format!(
        "{partial}) and **[listen](out/mix.flac)**.\n\n![Artwork](https://example.org/render?id=2)\n\n"
    );
    presenter.prepare(&engine, &complete).unwrap();
    let expected = expected(&[
        (MediaKind::Video, "https://example.org/motion.MP4?raw=1"),
        (MediaKind::Audio, "out/mix.flac"),
        (MediaKind::Image, "https://example.org/render?id=2"),
    ]);
    assert_eq!(destinations(&presenter), expected);
    let mut presenter = MarkdownPresenter::default();
    presenter.prepare(&engine, &complete).unwrap();
    assert_eq!(destinations(&presenter), expected);
}

#[test]
fn prose_examples_ordinary_files_and_unsafe_schemes_do_not_become_previews() {
    let mut presenter = MarkdownPresenter::default();
    presenter
        .prepare(
            &MarkdownEngine::new(),
            r"[code](src/lib.rs) [page](https://example.org/?name=out.mp4)
`[fake](fake.gif)` [fake](javascript:foo.png) [host](https://example.png)
[real](docs/shot.GIF#frame) ![second](detail.webp)

```md
[example](fake.wav)
```",
        )
        .unwrap();
    assert_eq!(
        destinations(&presenter),
        expected(&[
            (MediaKind::Image, "docs/shot.GIF"),
            (MediaKind::Image, "detail.webp")
        ])
    );
}

#[test]
fn an_audio_link_uses_its_label_as_the_track_title_and_preserves_surrounding_prose() {
    let mut presenter = MarkdownPresenter::default();
    presenter
        .prepare(
            &MarkdownEngine::new(),
            "[First mix](mix.wav)\n\nTry [the edit](edit.mp3) too.",
        )
        .unwrap();
    let standalone = presenter.leaf(0).unwrap();
    let standalone = standalone.paragraph().unwrap();
    let mut links = Vec::new();
    collect(standalone, &mut links);
    assert_eq!(links[0].labeled().1, "First mix");
    assert!(!has_prose(standalone));
    assert!(has_prose(presenter.leaf(1).unwrap().paragraph().unwrap()));
}

#[test]
fn image_descriptions_stay_out_of_prose_and_selection_without_hiding_adjacent_links() {
    use crate::ui::markdown::inline::flatten_inline_with_swatches;

    let mut presenter = MarkdownPresenter::default();
    presenter
        .prepare(
            &MarkdownEngine::new(),
            "![Generate a **wide** banner](banner.png) ![Second prompt](detail.png)\n\nSee ![Internal prompt](final.png)[the original](https://example.org/final.png).",
        )
        .unwrap();
    let gallery = presenter.leaf(0).unwrap();
    let gallery = gallery.paragraph().unwrap();
    assert!(!has_prose(gallery));
    assert!(
        flatten_inline_with_swatches(gallery)
            .source
            .trim()
            .is_empty()
    );
    let mixed = presenter.leaf(1).unwrap();
    let mixed = mixed.paragraph().unwrap();
    assert!(has_prose(mixed));
    let visible = flatten_inline_with_swatches(mixed);
    assert_eq!(visible.source, "See the original.");
    assert_eq!(visible.links.len(), 1);
    assert_eq!(destinations(&presenter).len(), 4);
}

#[test]
fn separate_image_links_make_one_gallery_in_streamed_and_whole_replies() {
    let engine = MarkdownEngine::new();
    for source in [
        "[Front](one.jpg)\n\n![Back](two.webp)\n\n**[Detail](three.png)**",
        "- [Front](one.jpg)\n- ![Back](two.webp)\n- [Detail](three.png)",
    ] {
        let mut presenter = MarkdownPresenter::default();
        for end in 1..=source.len() {
            presenter
                .prepare_streaming(&engine, source.get(..end).unwrap())
                .unwrap();
        }
        assert_eq!(presenter.projected_count(), Some(1));
        assert_eq!(
            destinations(&presenter),
            expected(&[
                (MediaKind::Image, "one.jpg"),
                (MediaKind::Image, "two.webp"),
                (MediaKind::Image, "three.png")
            ])
        );
        presenter.prepare(&engine, source).unwrap();
        presenter.prepare_document().unwrap();
        let [Block::Paragraph { spans, .. }] =
            presenter.document.as_ref().unwrap().document.blocks()
        else {
            panic!("the whole reply must also show one gallery");
        };
        assert!(!has_prose(spans));
        let mut images = Vec::new();
        collect(spans, &mut images);
        assert_eq!(images.len(), 3);
    }
}

#[test]
fn streaming_a_long_gallery_keeps_completed_images_and_stops_at_prose() {
    let mut presenter = MarkdownPresenter::default();
    let engine = MarkdownEngine::new();
    let mut source = String::new();
    for index in 0..18 {
        use std::fmt::Write as _;
        write!(source, "[Shot](shot-{index}.png").unwrap();
        presenter.prepare_streaming(&engine, &source).unwrap();
        assert_eq!(destinations(&presenter).len(), index);
        source.push_str(")\n\n");
        presenter.prepare_streaming(&engine, &source).unwrap();
        assert_eq!(destinations(&presenter).len(), index + 1);
    }
    source.push_str("The next version.\n\n[Final](final.png)");
    presenter.prepare(&engine, &source).unwrap();
    presenter.prepare_document().unwrap();
    assert_eq!(presenter.projected_count(), Some(4));
    let document = &presenter.document.as_ref().unwrap().document;
    assert_eq!(document.blocks().len(), 4);
    let Block::Paragraph { spans, .. } = &document.blocks()[2] else {
        panic!("prose between galleries remains visible");
    };
    assert_eq!(spans_text(spans), "The next version.");
    assert_eq!(destinations(&presenter).len(), 19);
}
