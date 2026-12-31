use aqua::UiApp;
use aqua_core::{DisplayItem, scene::HslTextShimmer};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::{
    element::{Container, Key},
    tree::hash_key,
};
use editor_aqua::{
    conversation::{
        compaction::{CompactionFrame, CompactionPhase},
        view::compaction,
    },
    ui::theme::ArtisanTheme,
};

fn frame(swap: Option<(CompactionPhase, f32)>) -> CompactionFrame {
    CompactionFrame {
        open: 1.0,
        draw: 1.0,
        label: 1.0,
        swap,
        pulse: None,
    }
}

fn node(app: &UiApp, key: &str) -> aqua_core::NodeId {
    let key = hash_key(Key::from(key));
    app.tree()
        .traverse()
        .into_iter()
        .find(|node| {
            app.tree()
                .get(*node)
                .is_some_and(|record| record.key == Some(key))
        })
        .unwrap()
}

const CLOCK: u64 = 41;

fn scopes(app: &mut UiApp) -> Vec<HslTextShimmer> {
    app.tree_mut()
        .emit_scene()
        .into_iter()
        .filter_map(|(_, item)| {
            if let DisplayItem::PushHslTextShimmer(shimmer) = item {
                Some(shimmer)
            } else {
                None
            }
        })
        .collect()
}

fn app() -> UiApp {
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    UiApp::new(fonts, SharedRuns::new())
}

#[test]
fn label_shimmers_only_while_it_reads_as_running() {
    let theme = ArtisanTheme::resolved();
    let mut app = app();
    let render = |phase, current, clock| {
        Container::new()
            .width(400.0)
            .height(40.0)
            .child(compaction::label(phase, None, current, &theme, clock))
            .build()
            .with_key("row")
    };
    app.mount(|_| render(CompactionPhase::Running, frame(None), Some(CLOCK)))
        .unwrap();
    app.set_viewport(400.0, 40.0, 1.0);
    app.build_frame().unwrap();
    assert_eq!(scopes(&mut app).len(), 1, "a running compaction shimmers");

    let outgoing = frame(Some((CompactionPhase::Running, 0.25)));
    app.refresh(vec![render(CompactionPhase::Done, outgoing, Some(CLOCK))])
        .unwrap();
    app.build_frame().unwrap();
    assert_eq!(
        scopes(&mut app).len(),
        1,
        "the outgoing Compacting label keeps shimmering until it has faded"
    );

    let incoming = frame(Some((CompactionPhase::Running, 0.75)));
    app.refresh(vec![render(CompactionPhase::Done, incoming, Some(CLOCK))])
        .unwrap();
    app.build_frame().unwrap();
    assert!(
        scopes(&mut app).is_empty(),
        "the incoming Compacted label is still"
    );

    app.refresh(vec![render(CompactionPhase::Running, frame(None), None)])
        .unwrap();
    app.build_frame().unwrap();
    assert!(
        scopes(&mut app).is_empty(),
        "reduced motion leaves a running label still"
    );
}

#[test]
fn long_model_switches_fit_both_names_in_a_narrow_transcript() {
    use aqua_ui::tree::NodeKind;
    use artisan_api::{EngineId, ModelSwitch, NamedModel};
    use editor_aqua::ui::{form::Form, kit::TextRole};

    let switch = ModelSwitch {
        from: NamedModel {
            engine: EngineId::Claude,
            name: "Build".into(),
        },
        to: NamedModel {
            engine: EngineId::Codex,
            name: "Reasoning preview model for comparison".into(),
        },
    };
    let layout = |width, form| {
        let mut theme = ArtisanTheme::resolved();
        theme.form = form;
        let mut app = app();
        app.mount(|_| {
            Container::row()
                .width(width)
                .style(TextRole::Prose.inherit(&theme))
                .child(compaction::label(
                    CompactionPhase::Done,
                    Some(&switch),
                    frame(None),
                    &theme,
                    None,
                ))
                .build()
        })
        .unwrap();
        app.set_viewport(width, 40.0, 1.0);
        app.build_frame().unwrap();
        let tree = app.tree();
        let displayed = node(&app, "compaction-shimmer");
        let shown = tree
            .traverse()
            .into_iter()
            .skip_while(|id| *id != displayed);
        let icons: Vec<_> = shown
            .clone()
            .filter_map(|id| {
                let NodeKind::Canvas(_) = &tree.get(id)?.kind else {
                    return None;
                };
                tree.visual_rect(id)
            })
            .collect();
        assert_eq!(icons.len(), 2, "missing provider icon: {icons:?}");
        for icon in icons {
            assert!(
                icon.w > 0.0 && (icon.w - icon.h).abs() < 1.0,
                "squashed provider: {icon:?}"
            );
        }
        [&switch.from.name, &switch.to.name].map(|name| {
            shown
                .clone()
                .find_map(|id| {
                    let NodeKind::Text(text) = &tree.get(id)?.kind else {
                        return None;
                    };
                    (text.text() == name).then_some(tree.visual_rect(id)?)
                })
                .unwrap()
        })
    };
    let [from, to] = layout(260.0, Form::Narrow);
    assert!(
        from.w > 0.0 && from.right() < to.x,
        "overlap: {from:?} {to:?}"
    );
    assert!(to.w > 0.0 && to.right() <= 260.0, "clipped: {to:?}");
    let [wide_from, wide_to] = layout(840.0, Form::Desktop);
    assert!(wide_to.w > to.w);
    assert!(
        (wide_from.w - from.w).abs() < 1.0,
        "short name truncated: {from:?} vs {wide_from:?}"
    );
}

#[test]
fn a_rebuilt_model_switch_label_never_paints_a_frame_without_its_shimmer() {
    let theme = ArtisanTheme::resolved();
    let mut app = app();
    let switch = artisan_api::ModelSwitch {
        from: artisan_api::NamedModel {
            engine: artisan_api::EngineId::Codex,
            name: "GPT 6.1 Sol".into(),
        },
        to: artisan_api::NamedModel {
            engine: artisan_api::EngineId::Claude,
            name: "Opus 5.5".into(),
        },
    };
    let render = |pulse: f32| {
        let mut current = frame(None);
        current.pulse = Some(pulse);
        Container::new()
            .width(400.0)
            .height(40.0)
            .child(compaction::label(
                CompactionPhase::Running,
                Some(&switch),
                current,
                &theme,
                Some(CLOCK),
            ))
            .build()
            .with_key("row")
    };
    app.mount(|_| render(0.1)).unwrap();
    app.set_viewport(400.0, 40.0, 1.0);
    app.build_frame().unwrap();
    let mut clocks = aqua::render::text::ShimmerClocks::default();
    let mut paint = |app: &mut UiApp, now: f64| {
        let scopes = scopes(app);
        clocks.begin_frame();
        let phases: Vec<f32> = scopes
            .iter()
            .map(|shimmer| clocks.phase(shimmer, now))
            .collect();
        clocks.end_frame();
        phases
    };
    assert_eq!(paint(&mut app, 0.0), vec![0.0], "the sweep starts");
    let label = node(&app, "compaction-shimmer");
    let width = app.tree().rect(label).unwrap().w;
    let mut previous = 0.0_f32;
    for (step, now) in [(0.2, 0.5), (0.3, 1.0), (0.4, 1.5)] {
        app.refresh(vec![render(step)]).unwrap();
        app.build_frame().unwrap();
        let phases = paint(&mut app, now);
        assert_eq!(
            phases.len(),
            1,
            "the frame painted right after a rebuild still shimmers"
        );
        assert!(
            phases[0] > previous,
            "the sweep continues across rebuilds instead of restarting: {phases:?} at {now}"
        );
        previous = phases[0];
    }
    let scope = scopes(&mut app)[0];
    assert!(
        (scope.map.bounds.w - width).abs() < 0.5,
        "the sweep spans the whole switch line"
    );
}
