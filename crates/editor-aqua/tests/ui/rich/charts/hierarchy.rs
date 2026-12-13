use aqua_core::NamedKey;
use test_support::editor::rich::MountedBody;

const TREE: &str = r#"{"name":"root","children":[{"name":"branch","children":[{"name":"leaf","value":6}]},{"name":"other","value":4}]}"#;

fn trail(chart: &MountedBody) -> Vec<usize> {
    let block = chart.block_id("hierarchy");
    (0..16)
        .filter(|node| chart.keyed(&format!("{block}-trail-{node}")).is_some())
        .collect()
}

const BASE: &str = "Hierarchy. Arrows explore nodes; Enter zooms; Backspace returns to parent; Escape returns to root.";

#[test]
fn equal_tree_preserves_focus_and_changed_tree_resets_it() {
    let mut chart = MountedBody::block("hierarchy", TREE);
    chart.press(NamedKey::Home);
    chart.press(NamedKey::Right);
    chart.press(NamedKey::Enter);
    assert_eq!(trail(&chart), [0, 1]);
    chart.replace("hierarchy", TREE);
    assert_eq!(trail(&chart), [0, 1]);
    chart.replace("hierarchy", r#"{"name":"different","value":3}"#);
    assert_eq!(trail(&chart), [0]);
    assert_eq!(chart.label(), BASE);
}

#[test]
fn keyboard_enters_leaf_and_parent_and_escape_return_to_root() {
    let mut chart = MountedBody::block("hierarchy", TREE);
    chart.press(NamedKey::Home);
    chart.press(NamedKey::Right);
    chart.press(NamedKey::Enter);
    assert_eq!(trail(&chart), [0, 1]);
    chart.press(NamedKey::End);
    chart.press(NamedKey::Enter);
    assert_eq!(trail(&chart), [0, 1, 2]);
    chart.press(NamedKey::Backspace);
    assert_eq!(trail(&chart), [0, 1]);
    chart.press(NamedKey::Escape);
    assert_eq!(trail(&chart), [0]);
}

#[test]
fn treemap_enters_branches_and_leaves_stay_in_context() {
    let mut chart = MountedBody::block("hierarchy", TREE);
    let (branch, leaf) = (chart.text_rect("branch"), chart.text_rect("leaf"));
    assert!(branch.y < leaf.y);
    chart.click_at(leaf.x + 4.0, leaf.y + leaf.h / 2.0);
    assert_eq!(trail(&chart), [0]);
    chart.click_at(branch.x + 4.0, branch.y + branch.h / 2.0);
    assert_eq!(trail(&chart), [0, 1]);
}

#[test]
fn hierarchy_labels_grow_with_the_text_size() {
    use editor_aqua::ui::preferences::{Preferences, SystemAccess};
    use editor_aqua::ui::theme::{FontSet, ThemeMode};
    let theme = |text_scale| {
        Preferences {
            theme: ThemeMode::Dark,
            surface_shading: editor_core::SurfaceShading::default(),
            fonts: FontSet::Spline,
            reduced_motion: None,
            high_contrast: false,
            zoom: editor_aqua::ui::preferences::Zoom::ACTUAL,
            streaming: editor_aqua::ui::preferences::StreamingMode::Smooth,
            artwork: editor_core::DisplayedArtwork::None,
            lower_frame_rate: false,
            vsync: true,
            system: SystemAccess {
                text_scale,
                ..SystemAccess::default()
            },
        }
        .theme()
    };
    let height = |text_scale| {
        MountedBody::themed(
            &test_support::editor::rich::fence("hierarchy", TREE),
            &theme(text_scale),
        )
        .text_rect("branch")
        .h
    };
    let (standard, larger) = (height(1.0), height(1.75));
    assert!(larger > standard * 1.5, "{standard} grew only to {larger}");
}

#[test]
fn old_layout_requests_use_the_same_treemap_and_drill_down() {
    let plain = MountedBody::block("hierarchy", TREE);
    for layout in ["flame", "icicle", "treemap"] {
        let model = TREE.replacen('{', &format!("{{\"layout\":\"{layout}\","), 1);
        let mut chart = MountedBody::block("hierarchy", &model);
        let branch = chart.text_rect("branch");
        assert_eq!(branch, plain.text_rect("branch"));
        assert_eq!(chart.text_rect("leaf"), plain.text_rect("leaf"));
        chart.click_at(branch.x + 4.0, branch.y + branch.h / 2.0);
        assert_eq!(trail(&chart), [0, 1]);
    }
}
