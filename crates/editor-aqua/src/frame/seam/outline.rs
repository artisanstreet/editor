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

fn edges(body: Rect, inset: f32) -> ([f32; 4], f32) {
    let x0 = body.x + inset;
    let y0 = body.y + inset;
    let x1 = (body.right() - inset).max(x0);
    let y1 = (body.bottom() - inset).max(y0);
    let radius = (Radius::Shell.px() - inset)
        .max(0.0)
        .min((x1 - x0) * 0.5)
        .min((y1 - y0) * 0.5);
    ([x0, y0, x1, y1], radius)
}

fn card(body: Rect, tab: Option<Rect>, inset: f32) -> Card {
    let ([x0, y0, x1, y1], radius) = edges(body, inset);
    let inner = Rect::from_edges(x0, y0, x1, y1);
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
    let left_fillet = shoulder(left - x0, y0 - top, inset);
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
    let ([x0, y0, x1, y1], radius) = edges(body, inset);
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
pub const TEXT_EDGE: f32 = EDGE + 1.0;

const STEPS: u16 = 32;

struct Contour {
    foot: f32,
    lift: f32,
    wall: f32,
    radius: f32,
    end: f32,
}

impl Contour {
    fn sides(card: &Card) -> (Option<Self>, Self) {
        let foot = card.inner.y;
        let lift = card
            .lip
            .as_ref()
            .map_or(0.0, |lip| LIFT.min((foot - lip.top) * 0.5).max(0.0));
        let side = |wall, radius| Self {
            foot,
            lift,
            wall,
            radius,
            end: wall + radius,
        };
        match &card.lip {
            Some(lip) => (
                (lip.left_fillet > 0.0).then(|| side(-lip.left, lip.left_fillet)),
                side(lip.right, lip.right_fillet),
            ),
            None => (None, side(card.inner.x, 0.0)),
        }
    }

    fn at(&self, x: f32) -> f32 {
        if x >= self.end {
            return self.foot;
        }
        let depth = corner_depth(x - self.wall, self.radius);
        self.foot - depth.min(self.lift)
    }

    fn bend(&self, reach: f32) -> f32 {
        let across = self.lift * 2.0f32.mul_add(reach + self.radius, -self.lift);
        self.end - across.max(0.0).sqrt()
    }

    fn distance(&self, x: f32, y: f32) -> f32 {
        let below_foot = y - self.foot;
        if x >= self.end {
            return below_foot;
        }
        let below_center = (below_foot + self.radius).max(0.0);
        let from_curve = (self.end - x).hypot(below_center) - self.radius;
        from_curve.min(below_foot + self.lift)
    }

    fn steps(&self) -> impl Iterator<Item = f32> + '_ {
        quarter_turn().map(|turn| self.radius.mul_add(1.0 - turn.cos(), self.wall))
    }
}

fn quarter_turn() -> impl Iterator<Item = f32> {
    (0..=STEPS).map(|step| f32::from(step) / f32::from(STEPS) * std::f32::consts::FRAC_PI_2)
}

fn lip(sheet: Rect, tab: Rect) -> Option<Rect> {
    (tab.w > 0.0 && tab.h > 0.0).then(|| {
        Rect::from_edges(
            sheet.x + tab.x,
            sheet.y - tab.h,
            sheet.x + tab.right(),
            sheet.y,
        )
    })
}

#[derive(Debug)]
pub struct Band {
    pub bounds: Rect,
    pub depth: [f32; 2],
}

fn pixel_steps(from: f32, to: f32, step: f32, scale: f32) -> Vec<f32> {
    let stride = (step * scale).round().max(1.0);
    let first = (from * scale).floor();
    let count = (to.mul_add(scale, -first) / stride).ceil().max(0.0);
    std::iter::successors(Some(0.0), |index| Some(index + 1.0))
        .take_while(|index| *index <= count)
        .map(|index| f32::mul_add(index, stride, first) / scale)
        .collect()
}

pub fn fade_profile(bounds: Rect, sheet: Rect, tab: Rect, scale: f32) -> Vec<Band> {
    let (left, right) = Contour::sides(&card(sheet, lip(sheet, tab), EDGE));
    let Some(left) = left else {
        return side_profile(bounds, &right, scale);
    };
    let middle =
        ((right.wall.midpoint(-left.wall) * scale).round() / scale).clamp(bounds.x, bounds.right());
    let mirrored = Rect::from_edges(-middle, bounds.y, -bounds.x, bounds.bottom());
    let mut bands = side_profile(mirrored, &left, scale);
    for band in &mut bands {
        band.bounds.x = -band.bounds.right();
    }
    let rest = Rect::from_edges(middle, bounds.y, bounds.right(), bounds.bottom());
    bands.extend(side_profile(rest, &right, scale));
    bands
}

fn side_profile(bounds: Rect, contour: &Contour, scale: f32) -> Vec<Band> {
    const COLUMN: f32 = 1.0;
    const ROW: f32 = 6.0;
    let reach = bounds.h - LIFT;
    let flat = |left: f32, right: f32, top: f32| Band {
        bounds: Rect::from_edges(left, top, right, top + reach),
        depth: [0.0, reach],
    };
    if contour.lift <= 0.0 {
        return vec![flat(bounds.x, bounds.right(), contour.foot)];
    }
    let within = |x: f32| x.clamp(bounds.x, bounds.right());
    let columns = pixel_steps(contour.bend(reach), contour.end, COLUMN, scale);
    let rows = pixel_steps(
        contour.foot - contour.lift,
        contour.foot + reach,
        ROW,
        scale,
    );
    let start = columns.first().copied().map_or(contour.end, within);
    let end = columns.last().copied().map_or(contour.end, within);
    let cells = columns.windows(2).flat_map(|column| {
        let (left, right) = (within(column[0]), within(column[1]));
        let middle = column[0].midpoint(column[1]);
        rows.windows(2).map(move |row| Band {
            bounds: Rect::from_edges(left, row[0], right, row[1]),
            depth: [
                contour.distance(middle, row[0]),
                contour.distance(middle, row[1]),
            ],
        })
    });
    std::iter::once(flat(bounds.x, start, contour.foot - contour.lift))
        .chain(cells)
        .chain([flat(end, bounds.right(), contour.foot)])
        .filter(|band| band.bounds.w > 0.0 && band.depth[0] < reach)
        .collect()
}

fn corner_depth(from_side: f32, radius: f32) -> f32 {
    let across = (radius - from_side).clamp(0.0, radius);
    radius - radius.mul_add(radius, -(across * across)).max(0.0).sqrt()
}

pub fn content_clip(bounds: Rect, sheet: Rect, tab: Rect, curve_inset: f32) -> Vec<PathCommand> {
    let (leading, trailing) = Contour::sides(&card(sheet, lip(sheet, tab), curve_inset));
    let Card {
        inner,
        radius,
        left_corner,
        right_corner,
        ..
    } = card(sheet, lip(sheet, tab), TEXT_EDGE);
    let depth = |x: f32, left: f32, right: f32| {
        corner_depth(x - inner.x, left).max(corner_depth(inner.right() - x, right))
    };
    let top = |x: f32| {
        let corner = depth(x, left_corner, right_corner);
        let edge = leading
            .as_ref()
            .map_or_else(|| trailing.at(x), |left| left.at(-x).max(trailing.at(x)));
        if corner > 0.0 {
            edge.max(inner.y + corner)
        } else {
            edge
        }
    };
    let bottom = |x: f32| {
        bounds
            .bottom()
            .min(inner.bottom() - depth(x, radius, radius))
    };
    let across = |left: f32, right: f32| {
        let turns = quarter_turn().flat_map(|turn| {
            [
                left.mul_add(1.0 - turn.sin(), inner.x),
                right.mul_add(turn.sin() - 1.0, inner.right()),
            ]
        });
        let mut across = trailing
            .steps()
            .chain(leading.iter().flat_map(Contour::steps).map(|x| -x))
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
