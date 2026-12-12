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
fn the_tab_stroke_owns_the_join_only_when_the_drawer_is_aligned() {
    use editor_aqua::frame::seam::outline::{drawer, stroke};
    let body = Rect::from_edges(0.0, 42.0, 640.0, 480.0);
    for edge in [238.4, 628.0] {
        let tab = Rect::from_edges(0.0, 4.0, edge, body.y);
        for inset in [0.5, 1.5] {
            let panel = Rect::from_edges(0.0, body.y, edge, body.bottom());
            let contour = trace(body, Some(tab), inset);
            let joined = stroke(body, Some(tab), panel.w, inset);
            let [PathCommand::Move(start), PathCommand::Line(end)] = &joined[contour.len()..]
            else {
                panic!("the shoulder and its extension must be stroked together");
            };
            assert!(contour.contains(&PathCommand::Line(*start)));
            assert!(start.y < end.y);
            assert_eq!(
                drawer(panel, Some(tab), body.right(), inset).unwrap()[0],
                PathCommand::Move(*end)
            );
            let moving = panel.translate(-32.0, 0.0);
            assert_eq!(stroke(body, Some(tab), moving.right(), inset), contour);
            assert_eq!(
                drawer(moving, Some(tab), body.right(), inset).unwrap()[0],
                PathCommand::Move(Point::new(moving.right() - inset, body.y))
            );
            assert!(drawer(panel.translate(-edge, 0.0), Some(tab), body.right(), inset).is_none());
        }
    }
}
