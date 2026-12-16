use super::bare_button;
use aqua_core::{DisplayItem, Oklch};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;

#[test]
fn a_button_without_its_own_look_shows_only_its_content() {
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::column()
            .child(
                Container::row()
                    .child(
                        bare_button()
                            .child(Container::new().width(80.0).height(18.0).build())
                            .build()
                            .with_key("bare"),
                    )
                    .build(),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(400.0, 300.0, 1.0);
    app.build_frame().unwrap();
    let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("bare"));
    let node = app.tree().nodes_with_key(key)[0];
    let size = app.tree().rect(node).unwrap().size();
    assert_eq!((size.w, size.h), (80.0, 18.0));
    let painted = app.tree_mut().emit_scene();
    assert!(painted.iter().all(|(_, item)| !matches!(
        item,
        DisplayItem::Rect { fill, .. } if *fill != Oklch::TRANSPARENT
    )));
}
