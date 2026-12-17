use aqua_core::vector::PathCommand;
use aqua_core::{Point, Rect};
use editor_aqua::frame::seam::outline::trace;

#[test]
fn the_outline_does_not_cross_the_tab_opening() {
    let body = Rect::from_edges(0.0, 48.0, 800.0, 548.0);
    for left in [0.0, 4.0, 120.0, 500.0, 700.0] {
        let tab = Rect::from_edges(left, 8.0, left + 140.0, 48.0);
        for inset in [0.0, 1.0, 2.0] {
            let mut from = Point::ZERO;
            let center = tab.w.mul_add(0.5, tab.x).min(body.right() - 4.0);
            for command in trace(body, Some(tab), inset) {
                from = match command {
                    PathCommand::Move(to) | PathCommand::Arc { to, .. } => to,
                    PathCommand::Line(to) => {
                        assert!(
                            (from.y - (body.y + inset)).abs() > 1e-3
                                || (to.y - from.y).abs() > 1e-3
                                || !(from.x.min(to.x) < center && center < from.x.max(to.x)),
                            "the card's horizontal outline must stop at the selected tab"
                        );
                        to
                    }
                    PathCommand::Quadratic { .. }
                    | PathCommand::Cubic { .. }
                    | PathCommand::Close => from,
                };
            }
        }
    }
}

#[test]
fn insets_keep_the_same_width_around_convex_and_concave_corners() {
    let body = Rect::from_edges(0.0, 48.0, 800.0, 548.0);
    let tab = Rect::from_edges(200.0, 8.0, 400.0, 48.0);
    for inset in [0.0, 1.0, 2.0] {
        let corners = trace(body, Some(tab), inset)
            .into_iter()
            .filter_map(|command| match command {
                PathCommand::Arc { radii, sweep, .. } => Some((radii.x, sweep)),
                PathCommand::Move(_)
                | PathCommand::Line(_)
                | PathCommand::Quadratic { .. }
                | PathCommand::Cubic { .. }
                | PathCommand::Close => None,
            })
            .collect::<Vec<_>>();
        let cap = editor_aqua::frame::strip::RADIUS.px();
        assert_eq!(corners[0], (cap + inset, false));
        assert_eq!(corners[1], (cap - inset, true));
        assert_eq!(corners[2], (cap - inset, true));
        assert_eq!(corners[3], (cap + inset, false));
    }
}

#[test]
fn tabs_outside_the_sheet_leave_an_unbroken_card_outline() {
    let body = Rect::from_edges(0.0, 48.0, 800.0, 548.0);
    for tab in [
        Rect::from_edges(-250.0, 8.0, -50.0, 48.0),
        Rect::from_edges(850.0, 8.0, 1050.0, 48.0),
    ] {
        for inset in [0.0, 1.0, 2.0] {
            assert_eq!(trace(body, Some(tab), inset), trace(body, None, inset));
        }
    }
}

#[test]
fn moving_lips_only_rasterize_the_top_of_the_sheet() {
    use editor_aqua::frame::seam::outline::split;
    for height in [100.0, 500.0, 2000.0] {
        let sheet = Rect::from_edges(0.0, 48.0, 800.0, 48.0 + height);
        for left in [0.0, 120.0, 500.0] {
            for inset in [0.0, 1.0, 2.0] {
                let tab = Rect::from_edges(left, 8.0, left + 140.0, 48.0);
                let (top, body) = split(sheet, Some(tab), inset);
                let max_y = top
                    .iter()
                    .filter_map(|command| match command {
                        PathCommand::Move(to)
                        | PathCommand::Line(to)
                        | PathCommand::Arc { to, .. } => Some(to.y),
                        PathCommand::Quadratic { .. }
                        | PathCommand::Cubic { .. }
                        | PathCommand::Close => None,
                    })
                    .fold(f32::NEG_INFINITY, f32::max);
                test_support::assert_near!(max_y, body.y + 1.0);
                assert!(max_y <= sheet.y + 20.0);
                test_support::assert_near!(body.bottom(), sheet.bottom() - inset);
                test_support::assert_near!(body.x, sheet.x + inset);
                test_support::assert_near!(body.right(), sheet.right() - inset);
                assert_eq!(top.last(), Some(&PathCommand::Close));
            }
        }
    }
}

#[test]
fn transcript_fade_tracks_the_tab_when_the_panel_moves_and_the_title_resizes() {
    use editor_aqua::frame::seam::outline::{LIFT, content_clip, fade_profile};
    for offset in [0.0, 317.25] {
        let bounds = Rect::from_edges(offset + 2.0, 44.0 - LIFT, offset + 798.0, 68.0);
        for width in [140.5, 510.0, 805.0] {
            let tab = Rect::from_edges(0.0, 4.0, width, 42.0);
            let bands = fade_profile(bounds, tab);
            let first = bands.first().unwrap();
            let last = bands.last().unwrap();
            test_support::assert_near!(first.x, bounds.x);
            test_support::assert_near!(last.right(), bounds.right());
            test_support::assert_near!(first.y, bounds.y);
            for pair in bands.windows(2) {
                test_support::assert_near!(pair[0].right(), pair[1].x);
                assert!(pair[0].y <= pair[1].y);
                test_support::assert_near!(pair[0].h, pair[1].h);
            }
            if width < bounds.w {
                let shoulder = offset + width;
                assert!(first.right() < shoulder && last.x > shoulder);
                test_support::assert_near!(last.y, 44.0);
                let sheet = Rect::from_edges(offset, 42.0, offset + 800.0, 542.0);
                let path = content_clip(bounds, sheet, tab);
                let clip_top = |x: f32| {
                    path.windows(2)
                        .find_map(|points| match points {
                            [
                                PathCommand::Move(a) | PathCommand::Line(a),
                                PathCommand::Line(b),
                            ] if a.x <= x && x < b.x => Some(a.y + bounds.y),
                            _ => None,
                        })
                        .unwrap()
                };
                assert!(clip_top(width * 0.5) < 40.0);
                assert!(clip_top(width + 50.0) > 40.0);
            }
            let closed = Rect::from_edges(tab.x, tab.bottom(), tab.right(), tab.bottom());
            test_support::assert_near!(fade_profile(bounds, closed)[0].y, 44.0);
        }
    }
}

#[test]
fn the_open_drawer_wraps_the_tab_and_releases_it_while_sliding() {
    use editor_aqua::frame::seam::outline::{drawer, header};
    for edge in [238.4, 628.0] {
        let tab = Rect::from_edges(0.0, 4.0, edge, 42.0);
        let title = header(tab).unwrap();
        let panel = Rect::from_edges(title.x, title.bottom(), title.right(), 480.0);
        for inset in [0.5, 1.5] {
            let path = drawer(panel, Some(tab), inset).unwrap();
            let PathCommand::Move(start) = path[0] else {
                panic!("the inset outline must start above the drawer");
            };
            assert!(start.y < panel.y && start.y > tab.y);
            assert_eq!(path.last(), Some(&PathCommand::Close));
            let moving = panel.translate(-32.0, 0.0);
            let path = drawer(moving, Some(tab), inset).unwrap();
            assert_eq!(
                path[0],
                PathCommand::Move(Point::new(moving.right() - inset, panel.y))
            );
            assert!(drawer(panel.translate(-edge, 0.0), Some(tab), inset).is_none());
        }
    }
}

#[test]
fn sheet_content_is_clipped_only_at_corners_it_reaches() {
    use editor_aqua::frame::seam::outline::{EDGE, LIFT, content_clip};
    let sheet = Rect::from_edges(300.0, 42.0, 1100.0, 742.0);
    let reaches = |bounds: Rect, tab: Rect, corner: Point| {
        content_clip(bounds, sheet, tab)
            .into_iter()
            .filter_map(|command| match command {
                PathCommand::Move(to) | PathCommand::Line(to) => Some(to),
                PathCommand::Arc { .. }
                | PathCommand::Quadratic { .. }
                | PathCommand::Cubic { .. }
                | PathCommand::Close => None,
            })
            .any(|point| (point.x + bounds.x - corner.x).hypot(point.y + bounds.y - corner.y) < 4.0)
    };
    let full = Rect::from_edges(
        sheet.x + EDGE,
        sheet.y + EDGE - LIFT,
        sheet.right() - EDGE,
        sheet.bottom() - EDGE,
    );
    let beside_panel = Rect::from_edges(full.x, full.y, full.right() - 336.0, full.bottom());
    let open = Rect::from_edges(0.0, 4.0, 240.0, 42.0);
    for tab in [Rect::ZERO, open] {
        for (x, y) in [
            (full.right(), sheet.y + EDGE),
            (full.right(), full.bottom()),
            (full.x, full.bottom()),
        ] {
            assert!(!reaches(full, tab, Point::new(x, y)));
        }
        for y in [sheet.y + EDGE, full.bottom()] {
            assert!(reaches(
                beside_panel,
                tab,
                Point::new(beside_panel.right(), y)
            ));
        }
    }
    assert!(!reaches(
        full,
        Rect::ZERO,
        Point::new(full.x, sheet.y + EDGE)
    ));
    assert!(reaches(full, open, Point::new(full.x, full.y)));
}
