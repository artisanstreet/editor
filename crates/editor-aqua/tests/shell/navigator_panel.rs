use aqua_core::Point;
use aqua_ui::element::Container;
use artisan_api::{BlobHash, ItemId, OutlineEntry, Seq};
use editor_aqua::conversation::view::{Dispatch, navigator};
use editor_aqua::ui::theme::ArtisanTheme;
use editor_core::host::BlobImages;
use std::cell::RefCell;
use std::rc::Rc;

fn outline(count: usize) -> Vec<OutlineEntry> {
    (0..count)
        .map(|index| OutlineEntry {
            id: ItemId::from(format!("item-{index}")),
            position: index as Seq * 10,
            label: format!("turn {index}"),
            images: Vec::new(),
        })
        .collect()
}

fn mounted_panel(count: usize, jumps: Rc<RefCell<Vec<Seq>>>) -> aqua::UiApp {
    mounted(&outline(count), jumps, Rc::default())
}

fn mounted(
    markers: &[OutlineEntry],
    jumps: Rc<RefCell<Vec<Seq>>>,
    wanted: Rc<RefCell<Vec<BlobHash>>>,
) -> aqua::UiApp {
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::conversation::adapter::Action;
    let sink = jumps;
    let dispatch: Dispatch = Rc::new(move |action| {
        if let Action::Jump(position) = action {
            sink.borrow_mut().push(position);
        }
    });
    let menu = navigator::panel(
        markers,
        None,
        None,
        &ArtisanTheme::resolved(),
        navigator::PANEL_WIDTH,
        1.0,
        navigator::Services {
            dispatch,
            pictures: editor_aqua::ui::text::pictures::Pictures {
                images: BlobImages::default(),
                edge: artisan_api::Edge::SMALLEST,
                load: Rc::new(move |hash, _| wanted.borrow_mut().push(hash)),
            },
        },
    );
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(900.0)
            .height(700.0)
            .child(menu)
            .build()
    })
    .unwrap();
    app.set_viewport(900.0, 700.0, 1.0);
    app.build_frame().unwrap();
    app
}

fn row_center(app: &aqua::UiApp, id: &str) -> Point {
    let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(format!(
        "navigator-row-hit-{id}"
    )));
    let node = app.tree().sole_node_with_key(key).expect("row mounted");
    let bounds = app.tree().visual_rect(node).expect("row laid out");
    Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0)
}

fn press_and_release(app: &mut aqua::UiApp, at: Point) {
    use aqua_core::{InputEvent, PointerButton, PointerEvent, PointerKind};
    let pointer = PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: at,
        buttons: 1,
    };
    app.handle_input(&InputEvent::PointerMove(pointer));
    app.handle_input(&InputEvent::PointerDown(pointer, PointerButton::Primary));
    app.handle_input(&InputEvent::PointerUp(pointer, PointerButton::Primary));
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the fixture paints the header independently of the drawer under test"
)]
fn opening_the_drawer_keeps_the_transcript_fade_and_extra_rims_out_of_the_header() {
    use aqua_core::{BackgroundPaint, Size};
    use aqua_ui::style::Style;
    use editor_aqua::conversation::view::thread_frame;
    use editor_aqua::ui::{kit::surface::drawer, theme::ThemeMode};
    use test_support::editor::shell::render_region;

    let size = Size::new(320.0, 216.0);
    let theme = ArtisanTheme::for_mode(ThemeMode::Dark);
    let paint = |open: bool| {
        let header = Container::new()
            .width(size.w)
            .height(24.0)
            .style(
                Style::new().background_paint(BackgroundPaint::Solid(drawer::header_color(theme))),
            )
            .build();
        let fade = editor_aqua::ui::scroll_edge::gradient_band(
            editor_aqua::ui::scroll_edge::Edge::Top,
            theme.colors.text,
            32.0,
        )
        .style(Style::new().absolute_at(Some(0.0), Some(-8.0), Some(0.0), None));
        let body = thread_frame(
            Container::new().build(),
            vec![fade],
            None,
            open.then(|| drawer::build(theme, size.w, 1.0, Vec::new())),
            editor_aqua::conversation::view::Sheet {
                width: size.w,
                form: editor_aqua::ui::form::Form::Desktop,
            },
            1.0,
        );
        let view = Container::column()
            .width(size.w)
            .height(size.h)
            .child(header)
            .child(
                Container::new()
                    .width(size.w)
                    .height(size.h - 24.0)
                    .child(body)
                    .build(),
            )
            .build()
            .with_key("thread");
        render_region(size, view, "thread")
    };
    let closed = paint(false);
    let open = paint(true);
    let x = open.width() / 2;
    let header = open[(x, 8)];
    assert_ne!(
        closed[(x, 23)],
        header,
        "the closed thread fades into the tab"
    );
    for y in 16..27 {
        let pixel = open[(x, y)];
        assert!(
            pixel
                .0
                .iter()
                .zip(header.0)
                .all(|(a, b)| a.abs_diff(b) <= 2),
            "a band crosses the open drawer at row {y}: {pixel:?} against {header:?}"
        );
    }
}

#[test]
fn clicking_a_panel_row_jumps_to_its_turn() {
    let jumps = Rc::new(RefCell::new(Vec::new()));
    let mut app = mounted_panel(8, Rc::clone(&jumps));
    let at = row_center(&app, "item-3");
    press_and_release(&mut app, at);
    assert_eq!(&*jumps.borrow(), &[30]);
}

#[test]
fn clicking_a_row_of_the_scrolled_panel_jumps_to_its_turn() {
    use aqua_ui::tree::NodeKind;
    let jumps = Rc::new(RefCell::new(Vec::new()));
    let mut app = mounted_panel(40, Rc::clone(&jumps));
    let scroll = app
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            matches!(
                app.tree().get(*node).map(|r| &r.kind),
                Some(NodeKind::Scroll(_))
            )
        })
        .expect("panel list scrolls");
    assert!(app.tree_mut().scroll_to(scroll, Point::new(0.0, 360.0)));
    app.build_frame().unwrap();
    let at = row_center(&app, "item-12");
    press_and_release(&mut app, at);
    assert_eq!(&*jumps.borrow(), &[120]);
}

#[test]
fn only_the_images_of_prompts_on_screen_are_fetched() {
    let mut markers = outline(400);
    for marker in &mut markers {
        marker.images = vec![BlobHash(marker.id.to_string())];
    }
    let wanted = Rc::new(RefCell::new(Vec::new()));
    let _app = mounted(&markers, Rc::default(), Rc::clone(&wanted));
    let wanted = wanted.borrow();
    assert!(wanted.contains(&BlobHash("item-0".into())));
    assert!(!wanted.contains(&BlobHash("item-399".into())));
}
