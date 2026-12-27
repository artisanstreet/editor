use aqua::UiApp;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use editor_aqua::ui::marquee::Marquee;
use test_support::editor::ui::node_with_key;

#[test]
fn overflow_waits_then_scrolls_and_reduced_motion_stops() {
    let marquee = Marquee::new("note", "A long note that should not fit in a small space");
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = UiApp::new(fonts, SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(60.0)
            .height(20.0)
            .child(marquee.build(20.0))
            .build()
    })
    .unwrap();
    app.set_viewport(60.0, 20.0, 1.0);
    app.build_frame().unwrap();
    let mut marquee = marquee;
    let owner = node_with_key(&app, "note");
    assert!(marquee.advance(&mut app, owner, 0.0, false));
    let first = node_with_key(&app, "note-first");
    assert!(marquee.advance(&mut app, owner, 1.6, false));
    test_support::assert_near!(
        app.tree().get(first).unwrap().paint().transform.unwrap().tx,
        0.0
    );
    assert!(marquee.advance(&mut app, owner, 2.6, false));
    assert!((app.tree().get(first).unwrap().paint().transform.unwrap().tx + 36.0).abs() < 0.001);
    assert!(!marquee.advance(&mut app, owner, 2.7, true));
    test_support::assert_near!(
        app.tree().get(first).unwrap().paint().transform.unwrap().tx,
        0.0
    );
}
