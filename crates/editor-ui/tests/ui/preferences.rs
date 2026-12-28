use editor_ui::kit::TextRole;
use editor_ui::preferences::{Preferences, StreamingMode, SystemAccess, Zoom, ZoomStep};
use editor_ui::theme::{ArtisanTheme, Contrast, FontSet, Motion, ThemeMode};

fn preferences(system: SystemAccess) -> Preferences {
    Preferences {
        theme: ThemeMode::Light,
        fonts: FontSet::Spline,
        reduced_motion: None,
        high_contrast: false,
        zoom: Zoom::ACTUAL,
        streaming: StreamingMode::Smooth,
        artwork: editor_core::DisplayedArtwork::None,
        lower_frame_rate: false,
        vsync: true,
        form: editor_ui::form::Form::Desktop,
        system,
    }
}

#[test]
fn windows_accessibility_settings_reach_the_theme_unless_overridden() {
    let system = SystemAccess {
        reduced_motion: true,
        text_scale: 1.5,
        ..SystemAccess::default()
    };
    let followed = preferences(system).theme();
    assert_eq!(followed.colors.contrast, Contrast::Standard);
    assert_eq!(followed.interaction.motion, Motion::Reduced);
    assert!((followed.typography.scale - 1.5).abs() < f32::EPSILON);
    let overridden = Preferences {
        reduced_motion: Some(false),
        high_contrast: true,
        zoom: Zoom::from_percent(150),
        ..preferences(system)
    }
    .theme();
    assert_eq!(overridden.colors.contrast, Contrast::High);
    assert_eq!(overridden.interaction.motion, Motion::Full);
    assert!(
        (overridden.typography.scale - 1.5).abs() < f32::EPSILON,
        "scaling zooms the window, so the text keeps the system's text size"
    );
}

#[test]
fn higher_contrast_suspends_surface_shading_until_disabled() {
    use aqua_core::BackgroundPaint;
    use editor_ui::kit::surface::Depth;
    let mut chosen = preferences(SystemAccess::default());
    let paint = |prefs: Preferences| {
        let theme = prefs.theme();
        Depth::Raised.paint(&theme, theme.colors.frame)
    };
    let shaded = paint(chosen);
    assert!(matches!(shaded, BackgroundPaint::LinearGradient { .. }));
    chosen.high_contrast = true;
    assert!(matches!(paint(chosen), BackgroundPaint::Solid(_)));
    chosen.high_contrast = false;
    assert_eq!(paint(chosen), shaded);
}

#[test]
fn zoom_steps_walk_the_offered_scalings_and_stop_at_either_end() {
    let percent = |start: u32, steps: &[ZoomStep]| {
        steps
            .iter()
            .fold(Zoom::from_percent(start), |zoom, step| zoom.stepped(*step))
            .percent()
    };
    assert_eq!(percent(100, &[ZoomStep::In]), 110);
    assert_eq!(
        percent(100, &[ZoomStep::In, ZoomStep::In, ZoomStep::In]),
        150
    );
    assert_eq!(percent(100, &[ZoomStep::Out, ZoomStep::Out]), 80);
    assert_eq!(percent(200, &[ZoomStep::In]), 200);
    assert_eq!(percent(67, &[ZoomStep::Out]), 67);
    assert_eq!(percent(175, &[ZoomStep::Reset]), 100);
    assert_eq!(
        percent(105, &[ZoomStep::In]),
        110,
        "a scaling between two offered ones steps to the next offered one"
    );
}

#[test]
fn windows_text_size_and_motion_apply_without_enabling_higher_contrast() {
    use aqua::prelude::{OsPreferences, PrefState, PreferenceSource, TextScale};
    let os = OsPreferences {
        reduce_motion: PrefState::On,
        reduce_transparency: PrefState::Unknown,
        high_contrast: PrefState::On,
        forced_colors: aqua_protocol::prefs::ForcedColors::Unknown,
        accent: aqua_core::Reading::NotReported,
        text_scale: TextScale::from_percent(150),
        theme: aqua_protocol::shell::ColorScheme::Unknown,
        source: PreferenceSource::WindowsSystem,
    };
    let theme = preferences(SystemAccess::from_os(&os)).theme();
    assert_eq!(theme.colors.contrast, Contrast::Standard);
    assert_eq!(theme.interaction.motion, Motion::Reduced);
    assert!((theme.typography.scale - 1.5).abs() < f32::EPSILON);
}

fn text_height(element: aqua_ui::element::Element, text: &str) -> f32 {
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::Container;
    use aqua_ui::tree::NodeKind;
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| Container::new().width(160.0).child(element).build())
        .expect("the element mounts");
    app.set_viewport(400.0, 400.0, 1.0);
    app.build_frame().expect("the element draws");
    let tree = app.tree();
    let node = tree
        .traverse()
        .into_iter()
        .find(|node| {
            matches!(&tree.get(*node).expect("a traversed node exists").kind, NodeKind::Text(shown) if shown.text() == text)
        })
        .unwrap_or_else(|| panic!("{text:?} is shown"));
    tree.rect(node).expect("a shown text has a rect").h
}

fn label(theme: &ArtisanTheme) -> aqua_ui::element::Element {
    TextRole::Label
        .text(
            theme,
            "Larger text wraps onto more lines in the same column",
        )
        .wrap(true)
        .build()
}

fn account_menu(theme: &ArtisanTheme) -> aqua_ui::element::Element {
    use editor_ui::chrome::account::{Account, Identity, Sheet, menu};
    use editor_ui::chrome::limits::{Accounts, EngineLimits, Gauge, Limit};
    let account = Account {
        identity: Identity::of("Ada Lovelace", "ada@example.com", None),
        avatar: None,
        limits: vec![EngineLimits {
            engine: artisan_api::EngineId::Claude,
            gauge: Gauge::Meters(vec![Limit {
                label: "Week".into(),
                cadence: artisan_api::UsageCadence::Week,
                scope: None,
                used_percent: 40.0,
                resets_at: None,
                accounts: Accounts::One,
            }]),
        }],
    };
    menu(
        theme,
        &Sheet {
            account: &account,
            width: 160.0,
            emit: std::rc::Rc::new(|_| {}),
        },
    )
}

fn suggested_prompt(theme: &ArtisanTheme) -> aqua_ui::element::Element {
    use editor_ui::text::mount::EditorController;
    use editor_ui::text::{Editor, Mode};
    let controller = EditorController::new(Editor::new("", Mode::Prompt), |_| {});
    controller.set_suggestion(Some("Summarise".into()));
    controller.element(Mode::Prompt, theme, "")
}

#[test]
fn a_larger_text_size_reflows_labels() {
    let standard = preferences(SystemAccess::default()).theme();
    let larger = preferences(SystemAccess {
        text_scale: 1.75,
        ..SystemAccess::default()
    })
    .theme();
    let grows = |build: fn(&ArtisanTheme) -> aqua_ui::element::Element, text: &str| {
        let (larger, standard) = (
            text_height(build(&larger), text),
            text_height(build(&standard), text),
        );
        assert!(
            larger > standard * 1.5,
            "{text:?} grew from {standard} to only {larger}"
        );
    };
    grows(
        label,
        "Larger text wraps onto more lines in the same column",
    );
    grows(account_menu, "Ada Lovelace");
    grows(suggested_prompt, "Tab");
}

#[test]
fn artisan_scales_optically_and_keeps_rolling_counters_aligned() {
    use aqua_text::{SharedFonts, style::FontFeature};
    use editor_ui::carved::Type;

    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(directory.path());
    core.set_setting("font_set", "artisan".into()).unwrap();
    let theme = Preferences::from_core(&core, SystemAccess::default()).theme();
    let fonts = SharedFonts::without_system_fonts();
    editor_ui::fonts::register_bundled_fonts(&fonts);
    let width = |style: &_, words: &str| {
        aqua_text::layout::measure_text(&mut fonts.lock(), words, style, None, 1.0).0
    };
    let mut label = TextRole::Label.style(&theme);
    let display = Type::sans(64.0, 76.0, 400).style(&theme);
    let sample = "Ålesund 111 → 888";
    assert!(width(&display, sample) / display.size_px < width(&label, sample) / label.size_px);
    assert!(width(&label, sample) < width(&TextRole::LabelStrong.style(&theme), sample));
    assert!(width(&label, "111") < width(&label, "888"));
    label.font_features.push(FontFeature {
        tag: *b"tnum",
        value: 1,
    });
    assert!((width(&label, "111") - width(&label, "888")).abs() < 0.01);
}

#[test]
fn artisan_mono_preserves_each_caret_stop_when_joining_operators() {
    use aqua_text::{SharedFonts, layout::TextLayout, style::FontFeature};

    let fonts = SharedFonts::without_system_fonts();
    editor_ui::fonts::register_bundled_fonts(&fonts);
    let theme = Preferences {
        fonts: FontSet::Artisan,
        ..preferences(SystemAccess::default())
    }
    .theme();
    let mut style = TextRole::Code.style(&theme);
    let sample = "std::path -> ΩЖ ≠ ⌘ ┌─┐ ⣿";
    let mut layout = TextLayout::new();
    layout.set_text(sample, &style);
    let joined = layout.layout(&mut fonts.lock());
    let glyphs = &joined.lines[0].glyphs;
    assert_eq!(glyphs.len(), sample.chars().count());
    let cell_width = style.size_px * 0.6;
    let mut x = 0.0;
    for (byte, _) in sample.char_indices() {
        assert!(
            (layout.caret(byte).unwrap().x - x).abs() < 0.01,
            "byte {byte}"
        );
        x += cell_width;
    }
    assert!((layout.caret(sample.len()).unwrap().x - x).abs() < 0.01);
    for glyph in glyphs {
        assert_ne!(glyph.glyph_id, 0);
        assert_eq!(glyph.font_id, glyphs[0].font_id);
    }
    style.font_features.push(FontFeature {
        tag: *b"calt",
        value: 0,
    });
    layout.set_text(sample, &style);
    let plain = layout.layout(&mut fonts.lock());
    assert_ne!(glyphs[3].glyph_id, plain.lines[0].glyphs[3].glyph_id);
    assert!((joined.size.0 - plain.size.0).abs() < 0.01);
}

#[test]
fn combining_marks_follow_both_forms_of_a_and_stack_above_existing_accents() {
    use aqua_text::{SharedFonts, layout::TextLayout, style::FontFeature};

    let fonts = SharedFonts::without_system_fonts();
    editor_ui::fonts::register_bundled_fonts(&fonts);
    let theme = Preferences {
        fonts: FontSet::Artisan,
        ..preferences(SystemAccess::default())
    }
    .theme();
    for role in [TextRole::Label, TextRole::Code] {
        let mut style = role.style(&theme);
        let mut layout = TextLayout::new();
        let sample = "a\u{030d}ä\u{030d}";
        layout.set_text(sample, &style);
        let regular = layout.layout(&mut fonts.lock());
        style.font_features.push(FontFeature {
            tag: *b"ss03",
            value: 1,
        });
        layout.set_text(sample, &style);
        let alternate = layout.layout(&mut fonts.lock());
        let default = &regular.lines[0].glyphs;
        let single = &alternate.lines[0].glyphs;
        assert_ne!(default[0].glyph_id, single[0].glyph_id);
        assert_ne!(default[2].glyph_id, single[2].glyph_id);
        for glyphs in [default, single] {
            assert_eq!(glyphs.len(), 4);
            assert!(glyphs[1].y_offset > 0.0);
            assert!(glyphs[3].y_offset > glyphs[1].y_offset);
            for [base, mark] in glyphs.as_chunks::<2>().0 {
                let x = mark.x + mark.x_offset;
                assert!(base.x < x && x < base.x + base.w);
            }
        }
    }
}

#[test]
fn font_preferences_keep_label_measurement_and_nested_text_in_sync() {
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::Container;
    use aqua_ui::tree::NodeKind;
    use editor_ui::carved::Type;

    let fonts = SharedFonts::new();
    editor_ui::fonts::register_bundled_fonts(&fonts);
    let words = "Conversation settings and notifications";
    let width =
        |style| aqua_text::layout::measure_text(&mut fonts.lock(), words, &style, None, 1.0).0;
    let spline = preferences(SystemAccess::default()).theme();
    let artisan = Preferences {
        fonts: FontSet::Artisan,
        ..preferences(SystemAccess::default())
    }
    .theme();
    let system = Preferences {
        fonts: FontSet::System,
        ..preferences(SystemAccess::default())
    }
    .theme();
    for (theme, parent) in [(&spline, &system), (&system, &spline), (&artisan, &spline)] {
        let label = TextRole::Label.style(theme);
        let mut natural = label.clone();
        natural.letter_spacing_em = Some(0.0);
        let measured = width(label);
        match theme.typography.fonts {
            FontSet::Spline => assert!(measured < width(natural)),
            FontSet::System | FontSet::Artisan => assert!((measured - width(natural)).abs() < 0.01),
        }
        let control = Type::sans(14.0, 20.0, 400);
        let mut app = aqua::UiApp::new(fonts.clone(), SharedRuns::new());
        app.mount(|_| {
            Container::row()
                .style(TextRole::Prose.inherit(parent))
                .child(
                    control
                        .text(theme, theme.colors.text, words)
                        .wrap(false)
                        .build(),
                )
                .build()
        })
        .unwrap();
        app.set_viewport(900.0, 100.0, 1.0);
        app.build_frame().unwrap();
        let tree = app.tree();
        let node = tree
            .traverse()
            .into_iter()
            .find(|node| matches!(&tree.get(*node).unwrap().kind, NodeKind::Text(_)))
            .unwrap();
        let actual = tree.rect(node).unwrap().w;
        assert!(
            (actual - measured).abs() <= 1.0,
            "measured {measured}, laid out {actual}"
        );
    }
}

#[test]
fn tapping_a_phone_suggestion_inserts_an_undoable_draft_and_ignores_a_stale_tap() {
    use aqua_core::{InputEvent, PointerButton, PointerEvent, PointerKind};
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_ui::text::mount::{EditorController, EditorEvent};
    use editor_ui::text::{Editor, Mode};
    use std::{cell::Cell, rc::Rc};
    let changed = Rc::new(Cell::new(false));
    let notified = Rc::clone(&changed);
    let controller =
        EditorController::new(Editor::new("", Mode::Prompt), move |event| match event {
            EditorEvent::Changed => notified.set(true),
            EditorEvent::Submitted => panic!("a suggestion should stay editable"),
            EditorEvent::PresentationChanged
            | EditorEvent::SelectionChanged { .. }
            | EditorEvent::List(_)
            | EditorEvent::PastedFiles { .. } => {}
        });
    controller.set_suggestion(Some("Show the changes".into()));
    let mut theme = ArtisanTheme::resolved();
    theme.form = editor_ui::form::Form::Narrow;
    let element = controller.element(Mode::Prompt, &theme, "");
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| element).unwrap();
    app.set_viewport(390.0, 844.0, 1.0);
    app.build_frame().unwrap();
    let position = app
        .tree()
        .emit_semantics()
        .into_iter()
        .find(|node| node.label == "Use suggested message")
        .unwrap()
        .bounds
        .unwrap()
        .center();
    let mut tap = |position| {
        let finger = |buttons| PointerEvent {
            contact: 1,
            kind: PointerKind::Touch,
            position,
            buttons,
            detail: aqua_core::PointerDetail::NOT_REPORTED,
        };
        app.handle_input(&InputEvent::PointerDown(finger(1), PointerButton::Primary));
        app.handle_input(&InputEvent::PointerUp(finger(0), PointerButton::Primary));
        app.tree().focused()
    };
    let text = aqua_core::Point {
        x: 12.0,
        y: position.y,
    };
    assert!(tap(text).is_some());
    assert_eq!(controller.state().borrow().text(), "");
    tap(position);
    let state = controller.state();
    assert_eq!(state.borrow().text(), "Show the changes");
    assert!(changed.get());
    assert!(state.borrow_mut().undo());
    assert_eq!(state.borrow().text(), "");
    controller.set_suggestion(Some("A newer suggestion".into()));
    tap(position);
    assert_eq!(state.borrow().text(), "");
    controller.set_suggestion(Some("Show the changes".into()));
    state.borrow_mut().replace_input(None, "My own draft", None);
    tap(position);
    assert_eq!(state.borrow().text(), "My own draft");
}
