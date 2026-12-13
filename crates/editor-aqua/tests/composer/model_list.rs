use artisan_api::EngineId;
use editor_aqua::composer::model_list::{ListLayout, ModelScroll};
use editor_aqua::composer::picker::ModelRow;
use editor_aqua::ui::theme::ArtisanTheme;
use std::time::{Duration, Instant};

const VIEWPORT: f32 = 120.0;

fn model(engine: EngineId, id: &str) -> ModelRow {
    ModelRow::Model {
        engine,
        id: id.to_owned(),
        index: 0,
    }
}

fn rows() -> Vec<ModelRow> {
    let mut rows = vec![ModelRow::Engine(EngineId::Claude)];
    rows.extend((0..6).map(|i| model(EngineId::Claude, &format!("c{i}"))));
    rows.push(ModelRow::Engine(EngineId::Codex));
    rows.extend((0..6).map(|i| model(EngineId::Codex, &format!("x{i}"))));
    rows
}

#[test]
fn the_engine_bar_follows_the_section_under_it_and_lands_on_the_last_at_the_end() {
    let rows = rows();
    let layout = ListLayout::new(&ArtisanTheme::resolved(), &rows);
    assert_eq!(layout.spied(&rows, 0.0, VIEWPORT), Some(EngineId::Claude));
    let codex = layout.anchor(&rows, EngineId::Codex, VIEWPORT).unwrap();
    assert_eq!(layout.spied(&rows, codex, VIEWPORT), Some(EngineId::Codex));
    assert_eq!(
        layout.spied(&rows, codex - 60.0, VIEWPORT),
        Some(EngineId::Claude)
    );
    assert_eq!(
        layout.spied(&rows, layout.max_scroll(VIEWPORT), VIEWPORT),
        Some(EngineId::Codex)
    );
}

#[test]
fn the_engine_bar_switches_when_the_scaled_section_heading_reaches_the_top() {
    use editor_aqua::ui::preferences::{Preferences, StreamingMode, SystemAccess};
    use editor_aqua::ui::theme::{FontSet, ThemeMode};
    let theme = Preferences {
        theme: ThemeMode::Dark,
        surface_shading: editor_core::SurfaceShading::default(),
        fonts: FontSet::Spline,
        reduced_motion: None,
        high_contrast: false,
        zoom: editor_aqua::ui::preferences::Zoom::ACTUAL,
        streaming: StreamingMode::Smooth,
        artwork: editor_core::DisplayedArtwork::None,
        lower_frame_rate: false,
        vsync: true,
        system: SystemAccess {
            text_scale: 2.25,
            ..SystemAccess::default()
        },
    }
    .theme();
    let rows = rows();
    let layout = ListLayout::new(&theme, &rows);
    let codex = layout.anchor(&rows, EngineId::Codex, VIEWPORT).unwrap();
    assert_eq!(
        layout.spied(&rows, codex - 40.0, VIEWPORT),
        Some(EngineId::Codex),
        "a 225% heading 40 px below the top is already at the top edge, so its engine is shown"
    );
}

#[test]
fn opening_centres_the_current_model_without_scrolling_past_the_ends() {
    let rows = rows();
    let layout = ListLayout::new(&ArtisanTheme::resolved(), &rows);
    let first = layout
        .centred(&rows, EngineId::Claude, "c0", VIEWPORT)
        .unwrap();
    test_support::assert_near!(first, 0.0);
    let last = layout
        .centred(&rows, EngineId::Codex, "x5", VIEWPORT)
        .unwrap();
    test_support::assert_near!(last, layout.max_scroll(VIEWPORT));
    assert!(
        layout
            .centred(&rows, EngineId::Codex, "gone", VIEWPORT)
            .is_none()
    );
}

#[test]
fn a_reader_scrolling_during_a_jump_takes_over() {
    let mut scroll = ModelScroll::default();
    let now = Instant::now();
    scroll.open(0.0);
    scroll.jump(EngineId::Codex, 200.0);
    let first = scroll.offset(0.0, 400.0, now, false);
    let second = scroll.offset(first, 400.0, now + Duration::from_millis(100), false);
    assert!(second > first);
    test_support::assert_near!(
        scroll.offset(second + 40.0, 400.0, now, false),
        second + 40.0
    );
    assert!(!scroll.jumping());
}

#[test]
fn coming_back_from_a_settings_pane_restores_the_list_position() {
    let mut scroll = ModelScroll::default();
    let now = Instant::now();
    scroll.open(0.0);
    test_support::assert_near!(scroll.offset(180.0, 400.0, now, false), 180.0);
    scroll.hide();
    test_support::assert_near!(scroll.offset(0.0, 400.0, now, false), 180.0);
}

#[test]
fn a_jump_right_after_the_wheel_moved_the_list_still_runs() {
    let start = Instant::now();
    let mut scroll = ModelScroll::default();
    scroll.open(0.0);
    scroll.offset(0.0, 600.0, start, false);
    scroll.jump(EngineId::Codex, 400.0);
    test_support::assert_near!(scroll.offset(120.0, 600.0, start, false), 120.0);
    assert!(scroll.jumping());
    let landed = scroll.offset(120.0, 600.0, start + Duration::from_millis(400), false);
    test_support::assert_near!(landed, 400.0);
    assert!(!scroll.jumping());
}
