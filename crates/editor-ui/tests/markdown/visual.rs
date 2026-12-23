use super::*;
use crate::ui::markdown::MarkdownEngine;
use crate::ui::markdown::presenter::BodyServices;
use crate::ui::markdown::presenter::MarkdownPresenter;
use crate::ui::markdown::presenter::SelectionPlace;
use crate::ui::markdown::visual::BodyContext;
use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Role, SemanticNode};
use aqua_text::{SharedFonts, SharedRuns};
use std::cell::RefCell;
use std::rc::Rc;

fn answer(source: &str, on_link: impl Fn(LinkAction) + 'static) -> aqua::UiApp {
    let on_link: Rc<dyn Fn(LinkAction)> = Rc::new(on_link);
    let engine = MarkdownEngine::new();
    let mut presenter = MarkdownPresenter::default();
    presenter.prepare(&engine, source).unwrap();
    presenter.prepare_document().unwrap();
    let glyph: crate::ui::markdown::GlyphFactory = Rc::new(|_, _, _| ui::Container::new().build());
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let on_color: Rc<dyn Fn(ShowCopyMenu)> = Rc::new(|_| {});
    let rendered = presenter
        .render(
            "answer",
            BodyContext {
                theme: &ArtisanTheme::resolved(),
                tone: BodyTone::Foreground,
                on_link: Some(&on_link),
                on_color: Some(&on_color),
                scope: None,
                images: &[],
            },
            SelectionPlace {
                document: SelectionDocumentId(1),
                order: &[0],
            },
            |index| SelectionSourceId(index as u64 + 1),
            BodyServices {
                glyph: &glyph,
                invalidate: &invalidate,
                charts: None,
                code: None,
            },
        )
        .unwrap();
    let fonts = SharedFonts::new();
    crate::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = aqua::UiApp::new(fonts, SharedRuns::new());
    app.mount(move |_| rendered.element).unwrap();
    app.set_viewport(600.0, 400.0, 1.0);
    app.build_frame().unwrap();
    app
}

fn semantics(app: &aqua::UiApp) -> Vec<SemanticNode> {
    app.tree().emit_semantics()
}

fn press(app: &mut aqua::UiApp, key: NamedKey) {
    let event = KeyEvent {
        key: Key::Named(key),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(event));
    app.handle_input(&InputEvent::KeyUp(event));
}

fn links(app: &aqua::UiApp) -> Vec<(String, bool)> {
    app.a11y_nodes()
        .unwrap()
        .2
        .into_iter()
        .filter_map(|node| node.text)
        .flat_map(|text| text.links)
        .map(|link| (link.label, link.focused))
        .collect()
}

#[test]
fn answer_links_are_announced_and_open_from_the_keyboard() {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&opened);
    let mut app = answer(
        "Read [the docs](https://docs.example) or [the guide](https://guide.example).",
        move |action| sink.borrow_mut().push(action),
    );
    assert_eq!(
        links(&app),
        vec![
            ("the docs".to_owned(), false),
            ("the guide".to_owned(), false)
        ]
    );
    press(&mut app, NamedKey::Tab);
    assert_eq!(
        links(&app),
        vec![
            ("the docs".to_owned(), true),
            ("the guide".to_owned(), false)
        ]
    );
    press(&mut app, NamedKey::Enter);
    assert_eq!(
        opened.borrow().as_slice(),
        &[LinkAction::OpenUrl("https://docs.example".to_owned())]
    );
}

#[test]
fn answer_headings_are_exposed_with_their_level() {
    let app = answer("# Overview\n\nBody text.\n\n### Details", |_| {});
    let headings: Vec<_> = semantics(&app)
        .into_iter()
        .filter_map(|node| match node.role {
            Role::Heading(level) => Some((level, node.label)),
            Role::Text
            | Role::PasswordField
            | Role::ComboBox
            | Role::Option
            | Role::Separator
            | Role::Tooltip
            | Role::Group
            | Role::Button
            | Role::Checkbox
            | Role::Switch
            | Role::RadioButton
            | Role::TextArea
            | Role::TextField
            | Role::List
            | Role::ListBox
            | Role::RadioGroup
            | Role::ListItem
            | Role::Tree
            | Role::TreeItem
            | Role::Table
            | Role::Row
            | Role::ColumnHeader
            | Role::Cell
            | Role::Slider
            | Role::ProgressIndicator
            | Role::TabList
            | Role::Tab
            | Role::Image
            | Role::ScrollRegion
            | Role::Dialog
            | Role::Menu
            | Role::MenuItem
            | Role::Link => None,
        })
        .collect();
    assert_eq!(
        headings,
        vec![(1, "Overview".to_owned()), (3, "Details".to_owned())]
    );
}

#[test]
fn colour_swatches_keep_their_value_in_the_accessible_text() {
    let app = answer("Use #ff0000 for errors.", |_| {});
    assert!(
        semantics(&app)
            .iter()
            .any(|node| node.label == "Use #ff0000 for errors."),
        "{:?}",
        semantics(&app)
            .iter()
            .map(|node| node.label.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn each_answer_paragraph_tells_assistive_tech_its_language() {
    let app = answer(
        "# Wie der Parser die einzelnen Wörter zerlegt und prüft\n\nDer Parser zerlegt den Text in einzelne Wörter und baut daraus einen Baum, den der Übersetzer anschließend prüft.\n\nThe parser splits the text into separate words and builds a tree that the compiler checks afterwards.\n\nOK",
        |_| {},
    );
    let mut spoken = semantics(&app);
    crate::ui::markdown::SpokenLanguages::default()
        .read(aqua::prelude::AquaWindowId::new(1).unwrap(), &mut spoken);
    let language = |start: &str| {
        spoken
            .iter()
            .find(|node| node.label.starts_with(start))
            .unwrap_or_else(|| panic!("{start:?} is in the answer"))
            .language
            .clone()
    };
    assert_eq!(language("Wie der Parser").as_deref(), Some("de"));
    assert_eq!(language("Der Parser").as_deref(), Some("de"));
    assert_eq!(language("The parser").as_deref(), Some("en"));
    assert_eq!(
        language("OK"),
        None,
        "too little text to tell keeps the window's language"
    );
}

#[test]
fn only_the_link_label_gets_gradient_ink_across_formatting_changes() {
    let theme = ArtisanTheme::resolved();
    let prepared = prepare_inline(
        &[
            Span::Text("Updated ".into()),
            Span::Link {
                label: vec![
                    Span::Strong(vec![Span::Text("PR".into())]),
                    Span::Text(" #".into()),
                    Span::Code("903".into()),
                ],
                destination: "https://github.com/artisanstreet/editor/pull/903".into(),
            },
            Span::Text(".".into()),
        ],
        &theme,
        SelectionSourceId(1),
        vec![0],
        "",
    );
    let styled = prepared.styled_spans_for(&theme, BodyTone::Foreground, None, None);
    let gradient_text: String = styled
        .iter()
        .filter(|span| span.gradient == Some(link_gradient(&theme)))
        .map(|span| span.text.as_str())
        .collect();
    assert_eq!(gradient_text, "PR #903");
    assert_eq!(prepared.links[0].range, 8..15);
}
