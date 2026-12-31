use aqua::UiApp;
use aqua_core::{Point, Rect};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use aqua_ui::events::hit_test;
use aqua_ui::style::Length;
use editor_aqua::conversation::view::thread_frame;
use editor_aqua::ui::kit::surface::drawer;
use editor_aqua::ui::theme::ArtisanTheme;
use test_support::editor::ui::node_with_key;

const WIDTH: f32 = 900.0;
const HEIGHT: f32 = 600.0;
const PANEL: f32 = 320.0;

fn frame(progress: f32) -> UiApp {
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| {
        let theme = ArtisanTheme::resolved();
        let composer = Container::new()
            .width(Length::Pct(100.0))
            .height(120.0)
            .build()
            .with_key("composer");
        let panel = drawer::build(&theme, PANEL, progress, Vec::new()).with_key("drawer");
        Container::new()
            .width(WIDTH)
            .height(HEIGHT)
            .child(thread_frame(
                Container::new().build(),
                Vec::new(),
                Some(composer),
                Some(panel),
                editor_aqua::conversation::view::Sheet {
                    width: WIDTH,
                    form: editor_aqua::ui::form::Form::Desktop,
                },
                1.0,
            ))
            .build()
    })
    .unwrap();
    app.set_viewport(WIDTH, HEIGHT, 1.0);
    app.build_frame().unwrap();
    app
}

fn sheet(app: &UiApp) -> Rect {
    let tree = app.tree();
    let clip = node_with_key(app, "drawer");
    let sheet = tree.get(clip).unwrap().children[0];
    tree.visual_rect(sheet).unwrap()
}

#[test]
fn the_open_drawer_leaves_a_gutter_and_still_covers_the_composer() {
    let app = frame(1.0);
    let tree = app.tree();
    let panel = node_with_key(&app, "drawer");
    let clip = tree.rect(panel).expect("get the drawer bounds");
    assert_eq!((clip.y, clip.bottom()), (0.0, HEIGHT));
    let sheet = sheet(&app);
    assert!(sheet.x > 0.0);
    test_support::assert_near!(sheet.x, clip.x);
    test_support::assert_near!(clip.right() - sheet.right(), sheet.x);
    test_support::assert_near!(clip.bottom() - sheet.bottom(), sheet.x);
    test_support::assert_near!(sheet.y, clip.y);
    let composer = tree.rect(node_with_key(&app, "composer")).unwrap();
    let probe = Point::new(PANEL / 2.0, composer.y + composer.h / 2.0);
    assert!(composer.contains(probe));
    let hit = hit_test(tree, probe).unwrap();
    assert!(tree.is_within(hit, panel));
}

#[test]
fn the_closed_drawer_hides_behind_the_card_edge() {
    let app = frame(0.0);
    assert!(sheet(&app).right() <= 0.0);
}

#[test]
fn the_sliding_drawer_keeps_the_left_gutter_clear() {
    let app = frame(0.5);
    let tree = app.tree();
    let panel = node_with_key(&app, "drawer");
    let clip = tree.rect(panel).expect("get the drawer bounds");
    let visible = clip.intersect(sheet(&app));
    assert!(visible.x > 0.0);
    assert!(visible.w > 0.0 && visible.w < clip.w);
    let gutter = Point::new(visible.x * 0.5, HEIGHT * 0.5);
    assert!(hit_test(tree, gutter).is_none_or(|hit| !tree.is_within(hit, panel)));
}
