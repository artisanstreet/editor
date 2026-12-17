use aqua_core::{DisplayItem, Oklch, Rect, Size};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use editor_ui::{
    backdrop::{areas, beside_strip},
    dialog::{Dialog, DialogHost},
    theme::ArtisanTheme,
};

#[test]
fn a_backdrop_blurs_the_title_strip_beside_the_window_controls() {
    let blurred = areas(
        Size {
            w: 1200.0,
            h: 800.0,
        },
        Size { w: 138.0, h: 48.0 },
    );
    assert_eq!(
        blurred,
        vec![
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1062.0,
                h: 48.0
            },
            Rect {
                x: 0.0,
                y: 48.0,
                w: 1200.0,
                h: 752.0
            },
        ]
    );
}

#[test]
fn a_backdrop_blurs_the_whole_window_without_drawn_controls() {
    let blurred = areas(
        Size {
            w: 1200.0,
            h: 800.0,
        },
        Size { w: 0.0, h: 0.0 },
    );
    assert_eq!(
        blurred,
        vec![Rect {
            x: 0.0,
            y: 0.0,
            w: 1200.0,
            h: 800.0
        }]
    );
}

#[test]
fn the_backdrop_leaves_a_strip_beside_the_dialog_uncovered() {
    let viewport = Size { w: 951.0, h: 669.0 };
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        w: 951.0,
        h: 669.0,
    };
    let strip = |left, right| aqua_core::Insets {
        left,
        right,
        top: 0.0,
        bottom: 0.0,
    };
    assert_eq!(
        beside_strip(whole, viewport, strip(0.0, 84.0)),
        Some(Rect { w: 867.0, ..whole })
    );
    assert_eq!(
        beside_strip(whole, viewport, strip(84.0, 0.0)),
        Some(Rect {
            x: 84.0,
            w: 867.0,
            ..whole
        })
    );
    let corner = Rect {
        x: 900.0,
        w: 51.0,
        ..whole
    };
    assert_eq!(beside_strip(corner, viewport, strip(0.0, 84.0)), None);
}

#[test]
fn an_open_dialog_leaves_the_blurred_window_behind_it_visible() {
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(800.0)
            .height(600.0)
            .build()
            .with_key("owner")
            .focusable(true)
    })
    .unwrap();
    app.set_viewport(800.0, 600.0, 1.0);
    app.build_frame().unwrap();
    assert!(app.focus_key("owner"));
    let owner = app.tree().focused().unwrap();
    let dialog = Dialog::new(
        "dialog",
        ArtisanTheme::resolved(),
        "Settings",
        Container::new().width(200.0).height(100.0).build(),
    );
    let _host = DialogHost::open(&mut app, owner, dialog).unwrap();
    app.build_frame().unwrap();
    let covers = |bounds: &Rect| bounds.w >= 800.0 && bounds.h >= 600.0;
    let scene = app.tree_mut().emit_scene();
    assert!(scene.iter().any(
        |(_, item)| matches!(item, DisplayItem::BackdropBlur { bounds, .. } if covers(bounds))
    ));
    assert!(!scene.iter().any(|(_, item)| matches!(
        item,
        DisplayItem::Rect { bounds, fill, border_color, .. }
            if covers(bounds) && (fill.alpha >= 1.0 || *border_color != Oklch::TRANSPARENT)
    )));
}
