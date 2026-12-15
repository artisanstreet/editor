use super::*;
use aqua_text::{SharedFonts, SharedRuns};

fn height(source: &str, width: f32) -> f32 {
    let fence = Fence::new(&CodeFence {
        language: None,
        closed: true,
        source: source.to_owned(),
        tokens: None,
        diagram: None,
    });
    let sources = fence.sources(&[1], &mut |i| SelectionSourceId(i as u64), 0);
    let card = fence
        .render(
            "code",
            &ArtisanTheme::resolved(),
            SelectionDocumentId(1),
            &sources,
            None,
            None,
        )
        .with_key("card");
    let fonts = SharedFonts::without_system_fonts();
    crate::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = aqua::UiApp::new(fonts, SharedRuns::new());
    app.mount(move |_| ui::Container::column().child(card).build())
        .unwrap();
    app.set_viewport(width, 3000.0, 1.0);
    app.build_frame().unwrap();
    let node = app
        .tree()
        .sole_node_with_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from("card")))
        .unwrap();
    app.tree().rect(node).unwrap().h
}

#[test]
fn code_grows_with_every_line_and_wraps_to_the_conversation_width() {
    let line = "let value = read_from_settings();\n";
    let short = height(&line.repeat(12), 600.0);
    let long = height(&line.repeat(36), 600.0);
    let longer = height(&line.repeat(48), 600.0);
    assert!(long > short * 2.0);
    assert!(longer > long);
    assert!(height(line, 140.0) > height(line, 600.0));
}
