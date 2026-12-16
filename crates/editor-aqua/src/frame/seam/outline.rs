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

struct Card {
    inner: Rect,
    radius: f32,
    left_corner: f32,
    right_corner: f32,
    lip: Option<Lip>,
}

struct Lip {
    left: f32,
    right: f32,
    top: f32,
    cap: f32,
    left_fillet: f32,
    right_fillet: f32,
}

fn card(body: Rect, tab: Option<Rect>, inset: f32) -> Card {
    let x0 = body.x + inset;
    let y0 = body.y + inset;
    let x1 = (body.right() - inset).max(x0);
    let y1 = (body.bottom() - inset).max(y0);
    let inner = Rect::from_edges(x0, y0, x1, y1);
    let radius = (Radius::Shell.px() - inset)
        .max(0.0)
        .min((x1 - x0) * 0.5)
        .min((y1 - y0) * 0.5);
    let Some(tab) = tab.filter(|tab| tab.right() > x0 && tab.x < x1 && tab.y + inset < y0) else {
        return Card {
            inner,
            radius,
            left_corner: radius,
            right_corner: radius,
            lip: None,
        };
    };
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
    Card {
        inner,
        radius,
        left_corner: radius.min((left - x0 - left_fillet).max(0.0)),
        right_corner: radius.min((x1 - right - right_fillet).max(0.0)),
        lip: Some(Lip {
            left,
            right,
            top,
            cap,
            left_fillet,
            right_fillet,
        }),
    }
}

pub fn trace(body: Rect, tab: Option<Rect>, inset: f32) -> Vec<PathCommand> {
    let Card {
        inner,
        radius,
        left_corner,
        right_corner,
        lip,
    } = card(body, tab, inset);
    let (x0, y0, x1, y1) = (inner.x, inner.y, inner.right(), inner.bottom());
    let line = |x, y| PathCommand::Line(Point::new(x, y));
    let mut path = Vec::new();
    if let Some(Lip {
        left,
        right,
        top,
        cap,
        left_fillet,
        right_fillet,
    }) = lip
    {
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
    } else {
        path.push(PathCommand::Move(Point::new(x0 + radius, y0)));
    }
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
pub const EDGE: f32 = crate::ui::kit::Space::S2.px();

const STEPS: u16 = 32;

struct Rise {
    top: f32,
    lift: f32,
    origin: f32,
    span: f32,
    start: f32,
    end: f32,
}

impl Rise {
    fn of(bounds: Rect, tab: Rect) -> Self {
        let lift = if tab.w > 0.0 {
            LIFT.min(tab.h * 0.5).max(0.0)
        } else {
            0.0
        };
        let shoulder = bounds.x + tab.right() - EDGE;
        let span = 5.0 * lift;
        let origin = shoulder + lift - span;
        Self {
            top: bounds.y + LIFT,
            lift,
            origin,
            span,
            start: origin.clamp(bounds.x, bounds.right()),
            end: (shoulder + lift).clamp(bounds.x, bounds.right()),
        }
    }

    fn at(&self, x: f32) -> f32 {
        if self.lift <= 0.0 {
            return self.top;
        }
        let t = ((x - self.origin) / self.span).clamp(0.0, 1.0);
        (self.lift * t * t).mul_add(2.0f32.mul_add(-t, 3.0), self.top - self.lift)
    }

    fn steps(&self) -> impl Iterator<Item = f32> + '_ {
        (0..=STEPS).map(|step| {
            if step == STEPS {
                self.end
            } else {
                (self.end - self.start).mul_add(f32::from(step) / f32::from(STEPS), self.start)
            }
        })
    }
}

pub fn fade_profile(bounds: Rect, tab: Rect) -> Vec<Rect> {
    let rise = Rise::of(bounds, tab);
    let band =
        |left: f32, right: f32, top: f32| Rect::from_edges(left, top, right, top + bounds.h - LIFT);
    if rise.lift <= 0.0 {
        return vec![band(bounds.x, bounds.right(), rise.top)];
    }
    let edges = rise.steps().collect::<Vec<_>>();
    std::iter::once(band(bounds.x, rise.start, rise.top - rise.lift))
        .chain(
            edges
                .windows(2)
                .map(|edge| band(edge[0], edge[1], rise.at(edge[0].midpoint(edge[1])))),
        )
        .chain([band(rise.end, bounds.right(), rise.top)])
        .filter(|band| band.w > 0.0)
        .collect()
}

fn corner_depth(from_side: f32, radius: f32) -> f32 {
    let across = (radius - from_side).clamp(0.0, radius);
    radius - radius.mul_add(radius, -(across * across)).max(0.0).sqrt()
}

pub fn content_clip(bounds: Rect, sheet: Rect, tab: Rect) -> Vec<PathCommand> {
    const MASK_INSET: f32 = 1.0;
    let rise = Rise::of(bounds, tab);
    let lip = (tab.w > 0.0 && tab.h > 0.0).then(|| {
        Rect::from_edges(
            sheet.x + tab.x,
            sheet.y - tab.h,
            sheet.x + tab.right(),
            sheet.y,
        )
    });
    let Card {
        inner,
        radius,
        left_corner,
        right_corner,
        ..
    } = card(sheet, lip, EDGE + MASK_INSET);
    let depth = |x: f32, left: f32, right: f32| {
        corner_depth(x - inner.x, left).max(corner_depth(inner.right() - x, right))
    };
    let top = |x: f32| {
        let corner = depth(x, left_corner, right_corner);
        let rise = rise.at(x) + MASK_INSET;
        if corner > 0.0 {
            rise.max(inner.y + corner)
        } else {
            rise
        }
    };
    let bottom = |x: f32| {
        bounds
            .bottom()
            .min(inner.bottom() - depth(x, radius, radius))
    };
    let across = |left: f32, right: f32| {
        let turns = (0..=STEPS).flat_map(|step| {
            let turn = f32::from(step) / f32::from(STEPS) * std::f32::consts::FRAC_PI_2;
            [
                left.mul_add(1.0 - turn.sin(), inner.x),
                right.mul_add(turn.sin() - 1.0, inner.right()),
            ]
        });
        let mut across = rise
            .steps()
            .chain(turns)
            .chain([bounds.x, bounds.right()])
            .filter(|x| (bounds.x..=bounds.right()).contains(x))
            .collect::<Vec<_>>();
        across.sort_by(f32::total_cmp);
        across.dedup();
        across
    };
    let over = across(left_corner, right_corner)
        .into_iter()
        .map(|x| Point::new(x - bounds.x, top(x) - bounds.y));
    let under = across(radius, radius)
        .into_iter()
        .rev()
        .map(|x| Point::new(x - bounds.x, bottom(x) - bounds.y));
    let mut points = over.chain(under);
    points
        .next()
        .map(PathCommand::Move)
        .into_iter()
        .chain(points.map(PathCommand::Line))
        .chain([PathCommand::Close])
        .collect()
}
