use super::prepare;

fn prepared(json: &str) -> Result<usize, String> {
    let value = serde_json::from_str(json).expect("the fixture is JSON");
    prepare(&value).map(|(_, model)| model.series.len())
}

#[test]
fn a_series_with_values_and_points_is_refused_instead_of_dropping_one() {
    let error =
        prepared(r#"{"series":[{"name":"latency","values":[1,2],"points":[["a",3],["b",4]]}]}"#)
            .expect_err("two datasets for one series are ambiguous");
    assert!(error.contains("series `latency` gives both `values` and `points`"));
}

#[test]
fn a_series_without_data_is_refused() {
    let error = prepared(r#"{"series":[{"name":"empty"}]}"#)
        .expect_err("a series with no data draws nothing");
    assert!(error.contains("series `empty` gives neither"));
}

#[test]
fn values_and_points_each_draw_their_series() {
    assert_eq!(
        prepared(r#"{"series":[{"values":[1,2]},{"points":[["c",3]]}]}"#),
        Ok(2)
    );
}

#[test]
fn the_keyboard_explorable_plot_announces_the_value_under_a_tap() {
    use super::{ChartState, Services, view};
    use crate::ui::theme::ArtisanTheme;
    use aqua_core::{InputEvent, PointerButton, PointerEvent, PointerKind, Role};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::ui;
    use std::rc::Rc;
    use std::sync::Arc;

    let value = serde_json::from_str(r#"{"series":[{"name":"latency","values":[1,2,3]}]}"#)
        .expect("the fixture is JSON");
    let (spec, model) = prepare(&value).expect("the fixture is a chart");
    let blank = || ui::Container::new().build();
    let services = Services {
        press: Rc::new(super::press),
        frame: Rc::new(|plot, _, _, _, _, _| {
            ui::Container::new()
                .width(500.0)
                .height(300.0)
                .child(plot)
                .build()
        }),
        label: Rc::new(move |_| blank()),
        readout: Rc::new(move |_, _, _| blank()),
        legend: Rc::new(move |_, _| blank()),
        reset: Rc::new(move |_| blank()),
        empty: Rc::new(move |_| blank()),
        navigation: Rc::new(|plot, _| plot),
    };
    let invalidate: Rc<dyn Fn()> = Rc::new(|| {});
    let spec = Arc::new(spec);
    let model = Arc::new(model);
    let state = ChartState::default();
    let chart = || {
        view(
            "chart",
            &ArtisanTheme::resolved(),
            &spec,
            &model,
            &state,
            &services,
            &invalidate,
        )
    };
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| chart()).unwrap();
    app.set_viewport(600.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let group = app
        .tree()
        .emit_semantics()
        .into_iter()
        .find(|node| node.role == Role::Group && node.label.starts_with("Chart. Arrows explore"))
        .expect("the plot is announced as a chart group");
    assert!(
        group.focusable,
        "assistive tech can focus the plot the keyboard reaches with Tab"
    );
    let origin = group.bounds.unwrap().center();
    let finger = |position, buttons| PointerEvent {
        kind: PointerKind::Touch,
        position,
        buttons,
        contact: 1,
        detail: aqua_core::PointerDetail::NOT_REPORTED,
    };
    let mut gestures = aqua::touch::TouchGestures::default();
    let mut send = |event| {
        let inputs = gestures.input(&event, aqua::Instant::ZERO, |at| {
            crate::ui::touch::target(&app, at, app.touch_target(at))
        });
        for input in inputs {
            app.handle_input(&input);
        }
    };
    send(InputEvent::PointerDown(
        finger(origin, 1),
        PointerButton::Primary,
    ));
    send(InputEvent::PointerUp(
        finger(origin, 0),
        PointerButton::Primary,
    ));
    app.refresh(vec![chart()]).unwrap();
    app.build_frame().unwrap();
    assert!(
        app.tree()
            .emit_semantics()
            .iter()
            .any(|node| node.label.contains("latency: 2"))
    );
}

#[test]
fn a_dense_chart_keeps_the_readout_extrema_and_breaks_in_the_line() {
    use crate::ui::rich::{self, Prepared, RichFence, charts};
    let mut points: Vec<_> = (0..32_000).map(|x| (x, Some(x % 3))).collect();
    points[7_301].1 = Some(400);
    points[7_302].1 = Some(-300);
    points[9_200].1 = None;
    let json = serde_json::json!({"series":[{"points":points}]}).to_string();
    let Some(RichFence::Ready(envelope)) = rich::prepare(Some("artisan-chart"), &json, true) else {
        panic!("a chart with many measurements must be explorable")
    };
    let Prepared::Chart(charts::Prepared::Chart(_, model)) = &envelope.block else {
        panic!("expected a line chart")
    };
    let view = model.x_domain(super::Mark::Line);
    let tracks = model.tracks(&[true], false, false);
    let sampled = super::plot::samples(&tracks[0], view, 220.0);
    assert!(sampled.len() < 1_400);
    for index in [0, 7_301, 7_302, 9_200, 31_999] {
        assert!(sampled.contains(&tracks[0][index]));
    }
    let position = model.nearest(15_001.1, view).unwrap();
    assert_eq!(model.value_at(0, model.xs[position]), Some(1.0));
}

#[test]
fn sparse_stacks_normalize_visible_contributions_without_filling_missing_columns() {
    let mut series = vec![
        serde_json::json!({"points":[[0,5],[0,3],[1,null],[2,1]]}),
        serde_json::json!({"points":[[0,-1],[1,2]]}),
    ];
    for index in 0..150 {
        let points: Vec<_> = (0..150).map(|x| (10 + index + x * 150, 5)).collect();
        series.push(serde_json::json!({"points":points}));
    }
    let (_, model) = prepare(&serde_json::json!({"series":series})).unwrap();
    let tracks = model.tracks(&[], true, true);
    assert_eq!(
        tracks[0],
        [
            (0.0, Some((0.0, 75.0))),
            (1.0, None),
            (2.0, Some((0.0, 100.0)))
        ]
    );
    assert_eq!(tracks[1][0], (0.0, Some((0.0, -25.0))));
    assert!(tracks.iter().map(Vec::len).sum::<usize>() <= 45_008);
    let hidden = model.tracks(&[true, false], true, true);
    assert_eq!(hidden[0][0], (0.0, Some((0.0, 100.0))));
    assert!(hidden[1].is_empty());
}

#[test]
fn signed_normalized_bars_stay_in_view_and_explicit_bounds_win() {
    let (mut style, model) = prepare(&serde_json::json!({
        "mark":"bar","normalize":true,"series":[{"values":[3]},{"values":[-1]}]
    }))
    .unwrap();
    for visible in [[true, true], [false, true], [true, false]] {
        let tracks = model.tracks(&visible, style.stacks(), style.normalize);
        let axis = super::plot::effective_axis(&style, &tracks);
        let ticks = super::model::y_ticks(
            &tracks,
            model.x_domain(style.mark),
            style.mark,
            style.stacks(),
            &axis,
        );
        for (start, end) in tracks.iter().flatten().filter_map(|(_, extent)| *extent) {
            let y = |value| ticks.domain.fraction_down(value).clamp(0.0, 1.0);
            assert!((y(end) - y(start)).abs() > 0.1, "{visible:?}");
        }
    }
    style.y.min = Some(-10.0);
    let tracks = model.tracks(&[], true, true);
    assert_eq!(
        super::plot::effective_axis(&style, &tracks).min,
        Some(-10.0)
    );
}

#[test]
fn percentage_thresholds_count_each_visible_contribution_in_display_units() {
    for values in [[3, 1], [300, 100]] {
        let (_, model) = prepare(&serde_json::json!({"normalize":true,
            "series":[{"values":[values[0]]},{"values":[values[1]]}]}))
        .unwrap();
        let count =
            |visible: &[bool]| super::model::at_or_above(&model.tracks(visible, true, true), 50.0);
        assert_eq!(count(&[]), (1, 2));
        assert_eq!(count(&[false, true]), (1, 1));
        assert_eq!(count(&[false, false]), (0, 0));
    }
}
