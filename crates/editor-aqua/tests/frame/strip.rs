use aqua::UiApp;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::{Container, Key};
use aqua_ui::tree::{NodeKind, hash_key};
use artisan_api::{ProjectId, ThreadId};
use editor_aqua::frame::sidebar::Event;
use editor_aqua::frame::strip::{self, Mark, OUTLINE_CHEVRON, Tab};
use editor_aqua::ui::form::Form;
use editor_aqua::ui::theme::ArtisanTheme;
use std::rc::Rc;

struct Placed {
    title_y: f32,
    labels: Vec<(String, f32, f32)>,
    chevron: Option<(f32, f32)>,
}

fn layout(outline: Option<f32>) -> Placed {
    layout_in(1200.0, "Open PR list", outline, Form::Desktop)
}

fn layout_in(width: f32, title: &'static str, outline: Option<f32>, form: Form) -> Placed {
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = UiApp::new(fonts, SharedRuns::new());
    app.mount(move |_| {
        let tab = Tab {
            id: ThreadId::new(),
            project: ProjectId::new(),
            trail: Vec::new(),
            title: title.to_owned(),
            location: Some("artisanstreet".to_owned()),
            url: None,
            mark: Mark::default(),
            active: true,
            outline,
        };
        let emit: Rc<dyn Fn(Event)> = Rc::new(|_| {});
        let mut theme = ArtisanTheme::resolved();
        theme.form = form;
        Container::row()
            .width(width)
            .children(strip::strip(&theme, &[tab], &emit))
            .build()
    })
    .expect("the test view lays out");
    app.set_viewport(1200.0, 200.0, 1.0);
    app.build_frame().expect("the test frame builds");
    let tree = app.tree();
    let labels = tree
        .traverse()
        .into_iter()
        .filter_map(|id| {
            let NodeKind::Text(text) = &tree.get(id)?.kind else {
                return None;
            };
            let rect = tree.rect(id)?;
            Some((text.text().to_owned(), rect.x, rect.right()))
        })
        .collect();
    let chevron_key = hash_key(Key::from(OUTLINE_CHEVRON));
    let chevron = tree
        .find_by_key(chevron_key)
        .and_then(|id| tree.rect(id))
        .map(|rect| (rect.x, rect.right()));
    let title_y = tree
        .traverse()
        .into_iter()
        .find_map(|id| {
            let NodeKind::Text(text) = &tree.get(id)?.kind else {
                return None;
            };
            (text.text() == title).then_some(tree.visual_rect(id)?.y)
        })
        .expect("the active tab title has a visual position");
    Placed {
        title_y,
        labels,
        chevron,
    }
}

#[test]
fn the_outline_chevron_follows_the_title_without_squeezing_the_labels() {
    let plain = layout(None);
    let outlined = layout(Some(0.0));
    let width = |placed: &Placed, label: &str| {
        placed
            .labels
            .iter()
            .find(|(text, ..)| text == label)
            .map(|(_, left, right)| right - left)
            .unwrap()
    };
    for label in ["artisanstreet", "Open PR list"] {
        assert!(width(&plain, label) > 0.0);
        test_support::assert_near!(width(&plain, label), width(&outlined, label), "{label}");
    }
    let title_right = outlined
        .labels
        .iter()
        .find(|(text, ..)| text == "Open PR list")
        .map(|(_, _, right)| *right)
        .unwrap();
    let (chevron_left, _) = outlined.chevron.unwrap();
    assert!(chevron_left >= title_right);
    assert!(chevron_left - title_right < 16.0);
}

#[test]
fn opening_the_drawer_eases_the_header_down_without_reflow() {
    let closed = layout(Some(0.0));
    let midway = layout(Some(0.5));
    let open = layout(Some(1.0));
    assert!(closed.title_y < midway.title_y && midway.title_y < open.title_y);
    assert_eq!(closed.labels, open.labels);
    assert_eq!(closed.chevron, open.chevron);
}

#[test]
fn a_long_title_shortens_instead_of_running_past_a_narrow_strip() {
    const WIDTH: f32 = 240.0;
    const TITLE: &str = "Compare the glyph path with the reference renderer";
    let placed = layout_in(WIDTH, TITLE, None, Form::Desktop);
    let (_, _, right) = placed
        .labels
        .iter()
        .find(|(text, ..)| text == TITLE)
        .expect("the title is laid out");
    assert!(*right < WIDTH, "{right}");
}

#[test]
fn a_phone_keeps_the_project_icon_clear_when_the_title_grows() {
    let title_start = |title| {
        let placed = layout_in(240.0, title, None, Form::Narrow);
        placed
            .labels
            .iter()
            .find(|(text, ..)| text == title)
            .unwrap()
            .1
    };
    let long = "Compare the glyph path with the reference renderer and identify the cause of the line spacing differences";
    test_support::assert_near!(title_start(long), title_start("Review"));
}
