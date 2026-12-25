use crate::wire::Outcome;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Area {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

pub(super) fn area(value: &Value, [width, height]: [&str; 2]) -> Option<Area> {
    let number = |name| value.get(name).and_then(Value::as_f64);
    Some(Area {
        x: number("x")?,
        y: number("y")?,
        width: number(width)?,
        height: number(height)?,
    })
}

type Spot = (f64, f64);

const SLACK: f64 = 4.0;
const WIDEST_SHADOW: f64 = 64.0;
const WIDEST_BORDER: f64 = 8.0;
const TALLEST_TITLE_BAR: f64 = 80.0;
const FRAME: [&str; 2] = ["w", "h"];
const NOWHERE: Spot = (0.0, 0.0);

impl Area {
    const fn corner(self) -> Spot {
        (self.x, self.y)
    }

    fn measures(self, other: Self) -> bool {
        (self.width - other.width).abs() <= 1.0 && (self.height - other.height).abs() <= 1.0
    }

    fn from(self, (left, top): Spot) -> Self {
        Self {
            x: self.x - left,
            y: self.y - top,
            ..self
        }
    }

    fn holds(self, other: Self) -> bool {
        other.x >= self.x - SLACK
            && other.y >= self.y - SLACK
            && other.x + other.width <= self.x + self.width + SLACK
            && other.y + other.height <= self.y + self.height + SLACK
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    InPage,
    Page,
    Picker,
    Window,
    Other,
}

#[derive(Clone, Copy, Debug)]
struct Row {
    index: Option<u64>,
    parent: Option<u64>,
    frame: Area,
    kind: Kind,
}

fn row(value: &Value) -> Option<Row> {
    let number = |name| value.get(name).and_then(Value::as_u64);
    let kind = if value.get("in_web_content") == Some(&Value::Bool(true)) {
        Kind::InPage
    } else {
        match value.get("role").and_then(Value::as_str) {
            Some("document web") => Kind::Page,
            Some("combo box") => Kind::Picker,
            Some("frame" | "window" | "dialog") => Kind::Window,
            Some(_) | None => Kind::Other,
        }
    };
    Some(Row {
        index: number("element_index"),
        parent: number("parent_index"),
        frame: area(value.get("frame")?, FRAME)?,
        kind,
    })
}

fn best(frames: &[Area], room: Area, origins: &[Spot]) -> Spot {
    origins
        .iter()
        .copied()
        .min_by_key(|origin| {
            frames
                .iter()
                .filter(|frame| !room.holds(frame.from(*origin)))
                .count()
        })
        .unwrap_or(NOWHERE)
}

const fn plus((x, y): Spot, (left, top): Spot) -> Spot {
    (x + left, y + top)
}

fn a_shadow((left, top): Spot) -> bool {
    left > 0.0 && left <= WIDEST_SHADOW && top > 0.0 && top <= WIDEST_SHADOW
}

fn in_a_shadow(outer: Area, inner: Area, window: Area) -> Option<Spot> {
    let left = inner.x;
    let top = inner.y + inner.height - window.height;
    let right = outer.width - left - inner.width;
    let bottom = outer.height - top - window.height;
    ((inner.width - window.width).abs() <= 1.0
        && a_shadow((left, top))
        && a_shadow((right, bottom)))
    .then_some((left, top))
}

fn shadow(rows: &[Row], window: Area) -> Option<Spot> {
    let outer = rows
        .iter()
        .find(|row| row.parent.is_none() && row.kind != Kind::InPage)?
        .frame;
    rows.iter()
        .filter(|row| row.kind != Kind::InPage && row.parent.is_some())
        .find_map(|row| {
            [row.frame.from(outer.corner()), row.frame]
                .into_iter()
                .find_map(|inner| in_a_shadow(outer, inner, window))
        })
}

fn beside_a_title_bar(rows: &[Row], window: Area) -> Option<Spot> {
    rows.iter()
        .filter(|row| row.kind == Kind::Window)
        .map(|row| {
            (
                (window.width - row.frame.width) / 2.0,
                window.height - row.frame.height,
            )
        })
        .find(|(side, spare)| {
            (0.0..=WIDEST_BORDER).contains(side) && *spare > *side && *spare <= TALLEST_TITLE_BAR
        })
        .map(|(side, spare)| (-side, side - spare))
}

fn in_a_picker(rows: &[Row], row: Row) -> bool {
    let above = |row: &Row| {
        let parent = row.parent?;
        rows.iter().copied().find(|row| row.index == Some(parent))
    };
    std::iter::successors(above(&row), above)
        .take(rows.len())
        .any(|row| row.kind == Kind::Picker)
}

fn native_origin(rows: &[Row], window: Area) -> Spot {
    let frames: Vec<Area> = rows
        .iter()
        .filter(|row| row.kind != Kind::InPage && !in_a_picker(rows, **row))
        .map(|row| row.frame)
        .collect();
    let beside_a_shadow = frames
        .iter()
        .filter(|frame| frame.measures(window))
        .map(|frame| frame.corner())
        .find(|corner| a_shadow(*corner) && *corner != window.corner());
    beside_a_shadow.unwrap_or_else(|| {
        let room = window.from(window.corner());
        let within_shadow = shadow(rows, window)
            .into_iter()
            .flat_map(|spot| [plus(window.corner(), spot), spot]);
        let origins: Vec<Spot> = within_shadow
            .chain([window.corner()])
            .chain(beside_a_title_bar(rows, window))
            .chain([NOWHERE])
            .collect();
        best(&frames, room, &origins)
    })
}

fn inset(rows: &[Row], page: Row) -> Option<Spot> {
    let above = |row: Row| {
        let parent = row.parent?;
        rows.iter().copied().find(|row| row.index == Some(parent))
    };
    let line: Vec<Row> = std::iter::successors(above(page), |row| above(*row))
        .take(rows.len())
        .collect();
    let outer = line.last()?.frame;
    line.iter().rev().find_map(|row| {
        [row.frame.from(outer.corner()), row.frame]
            .into_iter()
            .find(|inner| {
                a_shadow(inner.corner())
                    && a_shadow((
                        outer.width - inner.x - inner.width,
                        outer.height - inner.y - inner.height,
                    ))
            })
            .map(Area::corner)
    })
}

struct Origins {
    native: Spot,
    page: Spot,
}

fn origins(rows: &[Row], window: Area, native: Spot) -> Origins {
    let same = Origins {
        native,
        page: native,
    };
    let Some(page) = rows.iter().copied().find(|row| row.kind == Kind::Page) else {
        return same;
    };
    let within: Vec<Area> = rows
        .iter()
        .filter(|row| row.kind == Kind::InPage)
        .map(|row| row.frame)
        .collect();
    let plain = [native, window.corner(), NOWHERE];
    let shifted: Vec<Spot> = shadow(rows, window)
        .into_iter()
        .chain(inset(rows, page))
        .flat_map(|spot| [plus(window.corner(), spot), spot])
        .chain(plain)
        .collect();
    Origins {
        native,
        page: best(&within, page.frame.from(native), &shifted),
    }
}

fn rows(data: &Value) -> Vec<Row> {
    ["elements", "observations"]
        .into_iter()
        .filter_map(|list| data.get(list).and_then(Value::as_array))
        .flatten()
        .filter_map(row)
        .collect()
}

fn each_row(data: &mut Value, mut change: impl FnMut(Row, &mut Value)) {
    let Some(data) = data.as_object_mut() else {
        return;
    };
    for value in data
        .iter_mut()
        .filter(|(list, _)| matches!(list.as_str(), "elements" | "observations"))
        .filter_map(|(_, list)| list.as_array_mut())
        .flatten()
    {
        if let Some(known) = row(value) {
            change(known, value);
        }
    }
}

pub(super) fn place(data: &mut Value) {
    let Some(window) = data
        .get("window_bounds")
        .and_then(|bounds| area(bounds, ["width", "height"]))
        .filter(|window| window.width >= 1.0 && window.height >= 1.0)
    else {
        return;
    };
    let Some(width) = data.get("screenshot_width").and_then(Value::as_f64) else {
        return;
    };
    let scale = width / window.width;
    let rows = rows(data);
    let native = native_origin(&rows, window);
    let origins = origins(&rows, window, native);
    each_row(data, |row, value| {
        let (from, known) = if row.kind == Kind::InPage {
            (origins.page, None)
        } else {
            (origins.native, value.get("screenshot_frame"))
        };
        if known.is_none() {
            let frame = row.frame.from(from);
            value["screenshot_frame"] = json!({
                "x": frame.x * scale,
                "y": frame.y * scale,
                "w": frame.width * scale,
                "h": frame.height * scale,
            });
        }
    });
}

pub fn placed(outcome: Outcome) -> Outcome {
    match outcome {
        Outcome::Done { mut data, picture } => {
            place(&mut data);
            Outcome::Done { data, picture }
        }
        failed @ Outcome::Failed { .. } => failed,
    }
}
