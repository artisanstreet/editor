use aqua_core::NamedKey;
use test_support::editor::rich::{MountedBody, fence};

const CHART: &str = r#"{"mark":"line","series":[{"values":[1,2,3,4,5]}]}"#;
const BASE: &str =
    "Chart. Arrows explore values; Home and End select endpoints; Escape resets zoom.";

fn drag_across(chart: &mut MountedBody, from: f32, to: f32) {
    let plot = chart.rect(&format!("{}-plot", chart.block_id("chart")));
    let y = plot.y + plot.h / 2.0;
    chart.drag(
        (plot.w.mul_add(from, plot.x), y),
        (plot.w.mul_add(to, plot.x), y),
    );
}

fn zoomed(chart: &MountedBody) -> bool {
    chart
        .keyed(&format!("{}-reset", chart.block_id("chart")))
        .is_some()
}

#[test]
fn categorical_zoom_snaps_to_points_and_escape_resets_without_clearing_selection() {
    let mut chart = MountedBody::block("chart", CHART);
    drag_across(&mut chart, 1.1 / 4.0, 3.1 / 4.0);
    assert!(zoomed(&chart));
    chart.press(NamedKey::End);
    assert_eq!(chart.label(), format!("{BASE} 4; Series 1: 4"));
    chart.press(NamedKey::Home);
    assert_eq!(chart.label(), format!("{BASE} 3; Series 1: 3"));
    chart.press(NamedKey::Escape);
    assert!(!zoomed(&chart));
    assert_eq!(chart.label(), format!("{BASE} 3; Series 1: 3"));
}

#[test]
fn short_drag_does_not_zoom_and_model_identity_controls_reset() {
    let named = r#"{"mark":"line","series":[{"name":"Loads","values":[1,2,3,4,5]}]}"#;
    let mut chart = MountedBody::block("chart", named);
    drag_across(&mut chart, 0.0, 0.0025);
    assert!(!zoomed(&chart));
    let block = chart.block_id("chart");
    chart.click(&format!("{block}-legend-0"));
    chart.press(NamedKey::End);
    let hidden = format!("{BASE} 5; No values: ");
    assert_eq!(chart.label(), hidden);
    chart.edit(&fence("chart", named));
    assert_eq!(chart.label(), hidden);
    chart.replace(
        "chart",
        r#"{"mark":"line","series":[{"name":"Loads","values":[1,2,3,4,6]}]}"#,
    );
    assert_eq!(chart.label(), BASE);
    chart.press(NamedKey::End);
    assert_eq!(chart.label(), format!("{BASE} 5; Loads: 6"));
}

#[test]
fn anonymous_series_still_supports_zoom_and_value_inspection_without_a_placeholder_legend() {
    let mut chart = MountedBody::block("chart", CHART);
    assert!(!chart.shows("Series 1"));
    drag_across(&mut chart, 0.15, 0.85);
    assert!(zoomed(&chart));
    assert!(!chart.shows("Series 1"));
    chart.press(NamedKey::End);
    assert!(chart.label().contains("Series 1: 4"));
    chart.press(NamedKey::Escape);
    assert!(!zoomed(&chart));
}

#[test]
fn statistical_blocks_keep_the_title_and_data_without_the_extra_copy() {
    let stats = MountedBody::block(
        "stats",
        r#"{"title":"Traffic","subtitle":"Activity","caption":"Summary","tiles":[{"value":12,"label":"Requests"}]}"#,
    );
    assert!(stats.shows("Traffic"));
    assert!(stats.shows("Requests"));
    assert!(!stats.shows("Activity"));
    assert!(!stats.shows("Summary"));
}
