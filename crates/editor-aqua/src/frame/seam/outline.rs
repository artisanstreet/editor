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

pub fn header(tab: Rect) -> Option<Rect> {
    let gap = crate::ui::kit::Inset::Edge.px();
    (tab.w > 2.0 * gap && tab.h > gap)
        .then(|| Rect::from_edges(tab.x + gap, tab.y + gap, tab.right() - gap, tab.bottom()))
}

pub fn drawer(drawer: Rect, tab: Option<Rect>, inset: f32) -> Option<Vec<PathCommand>> {
    let gutter = crate::ui::kit::Inset::Edge.px();
    let right = drawer.right() - inset;
    let bottom = drawer.bottom() - inset;
    let left = drawer.x + inset;
    if right <= left.max(gutter) || bottom <= drawer.y {
        return None;
    }
    let half = (right - left) * 0.5;
    let radius = (Radius::Well.px() - inset)
        .min(half)
        .min((bottom - drawer.y) * 0.5);
    let line = |x, y| PathCommand::Line(Point::new(x, y));
    let Some(tab) = tab
        .and_then(header)
        .filter(|tab| (tab.right() - drawer.right()).abs() < 1.0 && (tab.x - drawer.x).abs() < 1.0)
    else {
        let bend = radius.min((right - gutter) * 0.5);
        return Some(vec![
            PathCommand::Move(Point::new(right, drawer.y)),
            line(right, bottom - bend),
            arc(bend, true, right - bend, bottom),
            line((gutter + radius).min(right - bend), bottom),
        ]);
    };
    let top = tab.y + inset;
    let cap = (Radius::Field.px() - inset)
        .min(half)
        .min((bottom - top) * 0.5);
    Some(vec![
        PathCommand::Move(Point::new(left + cap, top)),
        line(right - cap, top),
        arc(cap, true, right, top + cap),
        line(right, bottom - radius),
        arc(radius, true, right - radius, bottom),
        line(left + radius, bottom),
        arc(radius, true, left, bottom - radius),
        line(left, top + cap),
        arc(cap, true, left + cap, top),
        PathCommand::Close,
    ])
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

pub const LIFT: f32 = TAB.px();

pub fn fade_profile(bounds: Rect, tab: Rect) -> Vec<Rect> {
    const STEPS: u16 = 32;
    let lift = LIFT.min(tab.h * 0.5);
    let shoulder = bounds.x + tab.right() - crate::ui::kit::Space::S2.px();
    let span = 5.0 * lift;
    let origin = shoulder + lift - span;
    let start = origin.clamp(bounds.x, bounds.right());
    let end = (shoulder + lift).clamp(bounds.x, bounds.right());
    let mut bands = Vec::new();
    let mut push = |left: f32, right: f32, offset: f32| {
        if right > left {
            bands.push(Rect::from_edges(
                left,
                bounds.y + offset,
                right,
                bounds.bottom() - LIFT + offset,
            ));
        }
    };
    if lift <= 0.0 || tab.w <= 0.0 {
        push(bounds.x, bounds.right(), LIFT);
        return bands;
    }
    push(bounds.x, start, LIFT - lift);
    let mut x = start;
    for step in 1..=STEPS {
        let next = if step == STEPS {
            end
        } else {
            (end - start).mul_add(f32::from(step) / f32::from(STEPS), start)
        };
        let t = (x.midpoint(next) - origin) / span;
        push(
            x,
            next,
            (lift * t * t).mul_add(2.0f32.mul_add(-t, 3.0), LIFT - lift),
        );
        x = next;
    }
    push(end, bounds.right(), LIFT);
    bands
}

pub fn transcript_path(bounds: Rect, tab: Rect) -> Vec<PathCommand> {
    const MASK_INSET: f32 = 1.0;
    let mut commands = Vec::new();
    for band in fade_profile(bounds, tab) {
        let start = Point::new(band.x - bounds.x, band.y - bounds.y + MASK_INSET);
        commands.push(if commands.is_empty() {
            PathCommand::Move(start)
        } else {
            PathCommand::Line(start)
        });
        commands.push(PathCommand::Line(Point::new(
            band.right() - bounds.x,
            start.y,
        )));
    }
    commands.extend([
        PathCommand::Line(Point::new(bounds.w, bounds.h)),
        PathCommand::Line(Point::new(0.0, bounds.h)),
        PathCommand::Close,
    ]);
    commands
}
