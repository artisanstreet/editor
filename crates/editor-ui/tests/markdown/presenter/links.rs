use super::*;
use crate::ui::markdown::MarkdownEngine;

fn destinations(presenter: &MarkdownPresenter) -> Vec<(MediaKind, &str)> {
    let document = presenter.projected.as_ref().unwrap();
    let mut links = Vec::new();
    for row in 0..presenter.projected_count().unwrap() {
        if let Some(spans) = document.paragraph(row) {
            collect(spans, &mut links);
        }
    }
    links
        .into_iter()
        .map(|link| (link.target.kind, link.target.source))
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
    let expected = [
        (MediaKind::Video, "https://example.org/motion.MP4?raw=1"),
        (MediaKind::Audio, "out/mix.flac"),
        (MediaKind::Image, "https://example.org/render?id=2"),
    ];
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
        [
            (MediaKind::Image, "docs/shot.GIF"),
            (MediaKind::Image, "detail.webp")
        ]
    );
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
    let document = presenter.projected.as_ref().unwrap();
    let gallery = document.paragraph(0).unwrap();
    assert!(!has_prose(gallery));
    assert!(
        flatten_inline_with_swatches(gallery)
            .source
            .trim()
            .is_empty()
    );
    let mixed = document.paragraph(1).unwrap();
    assert!(has_prose(mixed));
    let visible = flatten_inline_with_swatches(mixed);
    assert_eq!(visible.source, "See the original.");
    assert_eq!(visible.links.len(), 1);
    assert_eq!(destinations(&presenter).len(), 4);
}
