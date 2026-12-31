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
    use editor_aqua::frame::seam::outline::{LIFT, TEXT_EDGE, content_clip, fade_profile};
    for offset in [0.0, 317.25] {
        let bounds = Rect::from_edges(offset + 2.0, 44.0 - LIFT, offset + 798.0, 68.0);
        for width in [140.5, 510.0, 805.0] {
            let tab = Rect::from_edges(0.0, 4.0, width, 42.0);
            let sheet = Rect::from_edges(offset, 42.0, offset + 800.0, 542.0);
            let bands = fade_profile(bounds, sheet, tab, 1.5);
            let first = bands.first().unwrap().bounds;
            let last = bands.last().unwrap().bounds;
            test_support::assert_near!(first.x, bounds.x);
            test_support::assert_near!(last.right(), bounds.right());
            test_support::assert_near!(first.y, bounds.y);
            if width < bounds.w {
                let shoulder = offset + width;
                assert!(first.right() < shoulder && last.x > shoulder);
                test_support::assert_near!(last.y, 44.0);
                let path = content_clip(bounds, sheet, tab, TEXT_EDGE);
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
            test_support::assert_near!(fade_profile(bounds, sheet, closed, 1.5)[0].bounds.y, 44.0);
        }
    }
}

#[test]
fn drawer_rises_with_the_list_and_keeps_one_contour_under_the_menu() {
    use editor_aqua::frame::seam::outline::Drawer;
    use editor_aqua::ui::kit::Inset;

    let gap = Inset::Edge.px();
    for (origin, offset, width) in [(0.0, 0.0, 238.4), (5.0, 38.0, 176.0)] {
        let sheet = Rect::from_edges(origin, 43.0, 720.0, 550.0);
        let tab = Rect::from_edges(origin + offset, 3.0, origin + width, sheet.y);
        let top = if offset > 0.0 { sheet.y + gap } else { sheet.y };
        let panel = Rect::from_edges(origin + gap, top, tab.right() - gap, 480.0);
        assert!(Drawer::new(sheet, Some(tab), panel.translate(-width, 0.0)).is_none());
        for progress in [0.35, 0.5, 0.8, 1.0] {
            let moving = panel.translate(width * (progress - 1.0), 0.0);
            let drawer = Drawer::new(sheet, Some(tab), moving).unwrap();
            for inset in [0.5, 1.5] {
                let path = drawer.edge(inset).unwrap();
                let points = path
                    .iter()
                    .filter_map(|command| match command {
                        PathCommand::Move(p)
                        | PathCommand::Line(p)
                        | PathCommand::Arc { to: p, .. } => Some(*p),
                        PathCommand::Close
                        | PathCommand::Quadratic { .. }
                        | PathCommand::Cubic { .. } => None,
                    })
                    .collect::<Vec<_>>();
                let highest = points.iter().map(|p| p.y).reduce(f32::min).unwrap();
                let expected = (tab.y + gap - top).mul_add(progress, top + inset);
                test_support::assert_near!(highest, expected);
                assert!(
                    points
                        .iter()
                        .any(|p| (p.x - moving.right() + inset).abs() < 0.01 && p.y < top)
                );
                assert!(
                    points
                        .iter()
                        .any(|p| (p.x - panel.x - inset).abs() < 0.01 && p.y > top)
                );
                assert!(points.iter().all(|p| p.y >= sheet.y || p.x >= tab.x));
                assert_eq!(path.last(), Some(&PathCommand::Close));
            }
        }
    }
}

#[test]
fn sheet_content_is_clipped_only_at_corners_it_reaches() {
    use editor_aqua::frame::seam::outline::{EDGE, LIFT, TEXT_EDGE, content_clip};
    let sheet = Rect::from_edges(300.0, 42.0, 1100.0, 742.0);
    let reaches = |bounds: Rect, tab: Rect, corner: Point| {
        content_clip(bounds, sheet, tab, TEXT_EDGE)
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

#[test]
fn scrolled_text_is_cut_at_one_distance_from_the_tab_curve() {
    use editor_aqua::frame::seam::outline::{EDGE, LIFT, TEXT_EDGE, content_clip};
    let sheet = Rect::from_edges(300.0, 42.0, 1100.0, 742.0);
    let bounds = Rect::from_edges(
        sheet.x + EDGE,
        sheet.y + EDGE - LIFT,
        sheet.right() - EDGE,
        sheet.bottom() - EDGE,
    );
    let tab = Rect::from_edges(0.0, 4.0, 240.0, 42.0);
    let lip = Rect::from_edges(sheet.x, sheet.y - tab.h, sheet.x + tab.right(), sheet.y);
    let (radius, end) = trace(sheet, Some(lip), 0.0)
        .into_iter()
        .filter_map(|command| match command {
            PathCommand::Arc {
                radii,
                sweep: false,
                to,
                ..
            } => Some((radii.x, to)),
            PathCommand::Arc { .. }
            | PathCommand::Move(_)
            | PathCommand::Line(_)
            | PathCommand::Quadratic { .. }
            | PathCommand::Cubic { .. }
            | PathCommand::Close => None,
        })
        .next_back()
        .unwrap();
    let center = Point::new(end.x, end.y - radius);
    let gaps = content_clip(bounds, sheet, tab, TEXT_EDGE)
        .into_iter()
        .filter_map(|command| match command {
            PathCommand::Move(to) | PathCommand::Line(to) => {
                Some(Point::new(to.x + bounds.x, to.y + bounds.y))
            }
            PathCommand::Arc { .. }
            | PathCommand::Quadratic { .. }
            | PathCommand::Cubic { .. }
            | PathCommand::Close => None,
        })
        .filter(|point| {
            point.x > lip.right() - EDGE
                && point.x < end.x
                && point.y > bounds.y + 2.0
                && point.y < sheet.y + LIFT
        })
        .map(|point| (point.x - center.x).hypot(point.y - center.y) - radius)
        .collect::<Vec<_>>();
    assert!(gaps.len() > 8);
    for gap in gaps {
        assert!((gap - TEXT_EDGE).abs() < 0.01, "{gap}");
    }
}

#[test]
fn the_fade_keeps_one_brightness_at_one_distance_from_the_tab_curve() {
    use editor_aqua::frame::seam::outline::{LIFT, fade_profile};
    let sheet = Rect::from_edges(300.25, 42.0, 1100.0, 742.0);
    let bounds = Rect::from_edges(302.25, 44.0 - LIFT, 1098.0, 88.0);
    let tab = Rect::from_edges(0.0, 4.0, 240.0, 42.0);
    let reach = bounds.h - LIFT;
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let bands = fade_profile(bounds, sheet, tab, scale);
        let depth_at = |x: f32, y: f32| {
            let mut covering = bands.iter().filter(|band| {
                band.bounds.x <= x
                    && x < band.bounds.right()
                    && band.bounds.y <= y
                    && y < band.bounds.bottom()
            });
            let depth = covering.next().map_or(reach, |band| {
                let along = (y - band.bounds.y) / band.bounds.h;
                (band.depth[1] - band.depth[0])
                    .mul_add(along, band.depth[0])
                    .clamp(0.0, reach)
            });
            assert!(covering.next().is_none(), "two bands paint {x}, {y}");
            depth
        };
        for row in 0..40_u8 {
            let y = f32::from(row) + 46.1;
            let across = (0..200_u8)
                .map(|step| depth_at(f32::from(step).mul_add(0.5, 470.1), y))
                .collect::<Vec<_>>();
            for pair in across.windows(2) {
                assert!(
                    (pair[0] - pair[1]).abs() < 1.6,
                    "the fade jumps from {} to {} at {scale}x, {y}",
                    pair[0],
                    pair[1]
                );
                assert!(pair[0] + 0.5 >= pair[1]);
            }
        }
    }
}

#[test]
fn inset_tabs_keep_the_scroll_fade_and_text_inside_both_shoulders() {
    use editor_aqua::frame::seam::outline::{EDGE, LIFT, TEXT_EDGE, content_clip, fade_profile};
    let sheet = Rect::from_edges(5.0, 43.0, 315.0, 545.0);
    let bounds = Rect::from_edges(7.0, sheet.y + EDGE - LIFT, 313.0, 84.0);
    let tab = Rect::from_edges(38.0, 3.0, 176.0, 43.0);
    let center = sheet.x + tab.x.midpoint(tab.right());
    for inset in [EDGE, TEXT_EDGE] {
        let mut sides = [0, 0];
        for command in content_clip(bounds, sheet, tab, inset) {
            if let PathCommand::Move(p) | PathCommand::Line(p) = command {
                let x = p.x + bounds.x;
                let y = p.y + bounds.y;
                if y < sheet.y + inset - 0.01 {
                    assert!(
                        x > sheet.x + tab.x - LIFT && x < sheet.x + tab.right() + LIFT,
                        "content escapes the tab at {x}, {y}"
                    );
                    sides[usize::from(x > center)] += 1;
                }
            }
        }
        assert!(sides.into_iter().all(|count| count > 1));
    }
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let bands = fade_profile(bounds, sheet, tab, scale);
        for (x, lift) in [(26.0, 0.0), (center, LIFT), (202.0, 0.0)] {
            let mut at = bands
                .iter()
                .filter(|band| band.bounds.x <= x && x < band.bounds.right());
            let top = at.next().unwrap().bounds.y;
            test_support::assert_near!(top, sheet.y + EDGE - lift);
            assert!(at.next().is_none(), "overlapping fades at {x} at {scale}x");
        }
    }
}
