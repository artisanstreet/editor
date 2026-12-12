use crate::frame::strip::RADIUS as TAB;
use crate::ui::kit::Radius;
use aqua_core::vector::PathCommand;
use aqua_core::{Point, Rect};

fn arc(radius: f32, sweep: bool, x: f32, y: f32) -> PathCommand {
    if radius > 0.0 {
        PathCommand::Arc {
            radii: Point::new(radius, radius),
            rotation_radians: 0.0,
            large: false,
            sweep,
            to: Point::new(x, y),
        }
    } else {
        PathCommand::Line(Point::new(x, y))
    }
}

fn shoulder(room: f32, height: f32, inset: f32) -> f32 {
    (TAB.px() + inset).min(room * 0.5).min(height * 0.5)
}

fn junction(tab: Option<Rect>, edge: f32, right: f32, inset: f32) -> Option<(Point, Point)> {
    let tab = tab.filter(|tab| tab.h > 0.0 && (tab.right() - edge).abs() < 0.5)?;
    let x = tab.right() - inset;
    let start = tab.bottom() + inset - shoulder((right - tab.right()).max(0.0), tab.h, inset);
    let end = tab.bottom()
        - crate::ui::kit::Space::S2
            .px()
            .min((tab.bottom() - start).max(0.0) * 0.5);
    (start < end).then_some((Point::new(x, start), Point::new(x, end)))
}

pub fn drawer(drawer: Rect, tab: Option<Rect>, right: f32, inset: f32) -> Option<Vec<PathCommand>> {
    let x = drawer.right() - inset;
    if x <= 0.0 || drawer.h <= 0.0 {
        return None;
    }
    let start =
        junction(tab, drawer.right(), right, inset).map_or(Point::new(x, drawer.y), |(_, end)| end);
    Some(vec![
        PathCommand::Move(start),
        PathCommand::Line(Point::new(x, drawer.bottom())),
    ])
}

pub fn stroke(body: Rect, tab: Option<Rect>, width: f32, inset: f32) -> Vec<PathCommand> {
    let mut path = trace(body, tab, inset);
    let edge = body.x + width;
    if width > inset
        && let Some((start, end)) = junction(tab, edge, body.right(), inset)
    {
        path.extend([PathCommand::Move(start), PathCommand::Line(end)]);
    }
    path
}

pub fn trace(body: Rect, tab: Option<Rect>, inset: f32) -> Vec<PathCommand> {
    let x0 = body.x + inset;
    let y0 = body.y + inset;
    let x1 = (body.right() - inset).max(x0);
    let y1 = (body.bottom() - inset).max(y0);
    let radius = (Radius::Shell.px() - inset)
        .max(0.0)
        .min((x1 - x0) * 0.5)
        .min((y1 - y0) * 0.5);
    let line = |x, y| PathCommand::Line(Point::new(x, y));
    let tab = tab.filter(|tab| tab.right() > x0 && tab.x < x1 && tab.y + inset < y0);
    let mut path = Vec::new();
    let (left_corner, right_corner) = if let Some(tab) = tab {
        let left = (tab.x + inset).clamp(x0, x1);
        let right = (tab.right() - inset).clamp(left, x1);
        let top = tab.y + inset;
        let cap = (TAB.px() - inset)
            .max(0.0)
            .min((right - left) * 0.5)
            .min((y0 - top) * 0.5);
        let left_fillet = (TAB.px() + inset)
            .min((left - x0) * 0.5)
            .min((y0 - top) * 0.5);
        let right_fillet = shoulder(x1 - right, y0 - top, inset);
        let left_corner = radius.min((left - x0 - left_fillet).max(0.0));
        let right_corner = radius.min((x1 - right - right_fillet).max(0.0));
        path.extend([
            PathCommand::Move(Point::new(x0 + left_corner, y0)),
            line(left - left_fillet, y0),
            arc(left_fillet, false, left, y0 - left_fillet),
            line(left, top + cap),
            arc(cap, true, left + cap, top),
            line(right - cap, top),
            arc(cap, true, right, top + cap),
            line(right, y0 - right_fillet),
            arc(right_fillet, false, right + right_fillet, y0),
        ]);
        (left_corner, right_corner)
    } else {
        path.push(PathCommand::Move(Point::new(x0 + radius, y0)));
        (radius, radius)
    };
    path.extend([
        line(x1 - right_corner, y0),
        arc(right_corner, true, x1, y0 + right_corner),
        line(x1, y1 - radius),
        arc(radius, true, x1 - radius, y1),
        line(x0 + radius, y1),
        arc(radius, true, x0, y1 - radius),
        line(x0, y0 + left_corner),
        arc(left_corner, true, x0 + left_corner, y0),
        PathCommand::Close,
    ]);
    path
}

pub fn split(body: Rect, tab: Option<Rect>, inset: f32) -> (Vec<PathCommand>, Rect) {
    let full = trace(body, tab, inset);
    let x0 = body.x + inset;
    let x1 = (body.right() - inset).max(x0);
    let y0 = body.y + inset;
    let y1 = (body.bottom() - inset).max(y0);
    let radius = (Radius::Shell.px() - inset)
        .max(0.0)
        .min((x1 - x0) * 0.5)
        .min((y1 - y0) * 0.5);
    let cut = (y0 + radius + 1.0).min(y1 - radius);
    if cut <= y0 {
        return (full, Rect::ZERO);
    }
    let mut top = full[..full.len() - 7].to_vec();
    top.extend([
        PathCommand::Line(Point::new(x1, cut)),
        PathCommand::Line(Point::new(x0, cut)),
    ]);
    top.extend_from_slice(&full[full.len() - 3..]);
    (top, Rect::from_edges(x0, cut - 1.0, x1, y1))
}
