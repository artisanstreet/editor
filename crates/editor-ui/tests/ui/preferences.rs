use editor_ui::kit::TextRole;
use editor_ui::preferences::{Preferences, StreamingMode, SystemAccess, Zoom, ZoomStep};
use editor_ui::theme::{ArtisanTheme, Contrast, FontSet, Motion, ThemeMode};

fn preferences(system: SystemAccess) -> Preferences {
    Preferences {
        theme: ThemeMode::Light,
        surface_shading: editor_core::SurfaceShading::default(),
        fonts: FontSet::Spline,
        reduced_motion: None,
        high_contrast: None,
        zoom: Zoom::ACTUAL,
        streaming: StreamingMode::Smooth,
        artwork: editor_core::DisplayedArtwork::None,
        lower_frame_rate: false,
        vsync: true,
        system,
    }
}

#[test]
fn windows_accessibility_settings_reach_the_theme_unless_overridden() {
    let system = SystemAccess {
        reduced_motion: true,
        high_contrast: true,
        text_scale: 1.5,
        ..SystemAccess::default()
    };
    let followed = preferences(system).theme();
    assert_eq!(followed.colors.contrast, Contrast::High);
    assert_eq!(followed.interaction.motion, Motion::Reduced);
    assert!((followed.typography.scale - 1.5).abs() < f32::EPSILON);
    let overridden = Preferences {
        reduced_motion: Some(false),
        high_contrast: Some(false),
        zoom: Zoom::from_percent(150),
        ..preferences(system)
    }
    .theme();
    assert_eq!(overridden.colors.contrast, Contrast::Standard);
    assert_eq!(overridden.interaction.motion, Motion::Full);
    assert!(
        (overridden.typography.scale - 1.5).abs() < f32::EPSILON,
        "scaling zooms the window, so the text keeps the system's text size"
    );
}

#[test]
fn higher_contrast_suspends_shading_and_restores_the_chosen_variant() {
    use editor_core::SurfaceShading;
    use editor_ui::kit::surface::Depth;
    let mut chosen = preferences(SystemAccess::default());
    chosen.surface_shading = SurfaceShading::Relief;
    let paint = |prefs: Preferences| {
        let theme = prefs.theme();
        Depth::Raised.paint(&theme, theme.colors.frame)
    };
    let original = |prefs: Preferences| {
        paint(Preferences {
            surface_shading: SurfaceShading::Original,
            ..prefs
        })
    };
    let shaded = paint(chosen);
    assert_ne!(shaded, original(chosen));
    chosen.system.high_contrast = true;
    assert_eq!(paint(chosen), original(chosen));
    chosen.high_contrast = Some(false);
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
fn windows_text_size_and_high_contrast_reach_the_theme() {
    use aqua::prelude::{OsPreferences, PrefState, PreferenceSource, TextScale};
    let os = OsPreferences {
        reduce_motion: PrefState::On,
        reduce_transparency: PrefState::Unknown,
        high_contrast: PrefState::On,
        text_scale: TextScale::from_percent(150),
        theme: aqua_protocol::shell::ColorScheme::Unknown,
        source: PreferenceSource::WindowsSystem,
    };
    let theme = preferences(SystemAccess::from_os(&os)).theme();
    assert_eq!(theme.colors.contrast, Contrast::High);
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
                forecast: None,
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
    let system = Preferences {
        fonts: FontSet::System,
        ..preferences(SystemAccess::default())
    }
    .theme();
    for (theme, parent) in [(&spline, &system), (&system, &spline)] {
        let label = TextRole::Label.style(theme);
        let mut natural = label.clone();
        natural.letter_spacing_em = Some(0.0);
        let measured = width(label);
        match theme.typography.fonts {
            FontSet::Spline => assert!(measured < width(natural)),
            FontSet::System => assert!((measured - width(natural)).abs() < 0.01),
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
