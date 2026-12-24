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

fn misfits(frames: &[Area], window: Area, (left, top): (f64, f64)) -> usize {
    const SLACK: f64 = 4.0;
    frames
        .iter()
        .filter(|frame| {
            let (x, y) = (frame.x - left, frame.y - top);
            x < -SLACK
                || y < -SLACK
                || x + frame.width > window.width + SLACK
                || y + frame.height > window.height + SLACK
        })
        .count()
}

fn origin(frames: &[Area], window: Area) -> (f64, f64) {
    let on_screen = (window.x, window.y);
    let in_window = (0.0, 0.0);
    if misfits(frames, window, in_window) < misfits(frames, window, on_screen) {
        in_window
    } else {
        on_screen
    }
}

pub(super) fn place(data: &mut Value) {
    const FRAME: [&str; 2] = ["w", "h"];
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
    let rows = |data: &Value| -> Vec<Value> {
        ["elements", "observations"]
            .into_iter()
            .filter_map(|list| data.get(list).and_then(Value::as_array))
            .flatten()
            .cloned()
            .collect()
    };
    let known = rows(data);
    if known
        .iter()
        .any(|element| element.get("screenshot_frame").is_some())
    {
        return;
    }
    let frames: Vec<Area> = known
        .iter()
        .filter_map(|element| area(element.get("frame")?, FRAME))
        .collect();
    let (left, top) = origin(&frames, window);
    let Some(data) = data.as_object_mut() else {
        return;
    };
    for element in data
        .iter_mut()
        .filter(|(list, _)| matches!(list.as_str(), "elements" | "observations"))
        .filter_map(|(_, list)| list.as_array_mut())
        .flatten()
    {
        let Some(frame) = element.get("frame").and_then(|frame| area(frame, FRAME)) else {
            continue;
        };
        element["screenshot_frame"] = json!({
            "x": (frame.x - left) * scale,
            "y": (frame.y - top) * scale,
            "w": frame.width * scale,
            "h": frame.height * scale,
        });
    }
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
