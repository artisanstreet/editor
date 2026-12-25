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

#[derive(Clone, Copy, Debug)]
struct Row {
    index: Option<u64>,
    parent: Option<u64>,
    frame: Area,
    in_page: bool,
    is_page: bool,
}

fn row(value: &Value) -> Option<Row> {
    let number = |name| value.get(name).and_then(Value::as_u64);
    let in_page = value.get("in_web_content") == Some(&Value::Bool(true));
    Some(Row {
        index: number("element_index"),
        parent: number("parent_index"),
        frame: area(value.get("frame")?, FRAME)?,
        in_page,
        is_page: !in_page && value.get("role").and_then(Value::as_str) == Some("document web"),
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

fn native_origin(rows: &[Row], window: Area) -> Spot {
    let frames: Vec<Area> = rows
        .iter()
        .filter(|row| !row.in_page)
        .map(|row| row.frame)
        .collect();
    let beside_a_shadow = frames
        .iter()
        .filter(|frame| frame.measures(window))
        .map(|frame| frame.corner())
        .find(|(x, y)| {
            *x > 0.0
                && *x <= WIDEST_SHADOW
                && *y > 0.0
                && *y <= WIDEST_SHADOW
                && (*x, *y) != window.corner()
        });
    beside_a_shadow.unwrap_or_else(|| {
        let room = window.from(window.corner());
        best(&frames, room, &[window.corner(), NOWHERE])
    })
}

fn shadow(rows: &[Row], page: Row) -> Option<Spot> {
    let above = |row: Row| {
        let parent = row.parent?;
        rows.iter().copied().find(|row| row.index == Some(parent))
    };
    let line: Vec<Row> = std::iter::successors(above(page), |row| above(*row))
        .take(rows.len())
        .collect();
    let outer = line.last()?.frame;
    let inside = |frame: Area, (x, y): Spot| {
        let sides = [
            x,
            outer.width - x - frame.width,
            outer.height - y - frame.height,
        ];
        y > 0.0
            && y <= WIDEST_SHADOW
            && sides
                .iter()
                .all(|side| *side > 0.0 && *side <= WIDEST_SHADOW)
    };
    line.iter().rev().find_map(|row| {
        [row.frame.from(outer.corner()).corner(), row.frame.corner()]
            .into_iter()
            .find(|spot| inside(row.frame, *spot))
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
    let Some(page) = rows.iter().copied().find(|row| row.is_page) else {
        return same;
    };
    let within: Vec<Area> = rows
        .iter()
        .filter(|row| row.in_page)
        .map(|row| row.frame)
        .collect();
    let plain = [native, window.corner(), NOWHERE];
    let shifted: Vec<Spot> = shadow(rows, page)
        .into_iter()
        .flat_map(|(left, top)| [window.corner(), NOWHERE].map(|(x, y)| (x + left, y + top)))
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
        let (from, known) = if row.in_page {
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
