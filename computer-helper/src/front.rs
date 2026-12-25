use crate::wire::Outcome;
use platform_macos::{
    apps::frontmost_pid, ax::bindings::focused_window_id_of_pid, windows::window_info_by_id,
};
use serde_json::{Value, json};

pub fn focused() -> Option<u32> {
    frontmost_pid()
        .and_then(focused_window_id_of_pid)
        .map(|window| window.root)
}

pub fn named(arguments: &str) -> String {
    let Ok(mut asked) = serde_json::from_str::<Value>(arguments) else {
        return arguments.to_owned();
    };
    let owner = asked
        .get("window_id")
        .and_then(Value::as_u64)
        .and_then(|window| u32::try_from(window).ok())
        .and_then(window_info_by_id)
        .map(|window| window.pid);
    if let (Some(0), Some(owner)) = (asked.get("pid").and_then(Value::as_i64), owner) {
        asked["pid"] = json!(owner);
    }
    asked.to_string()
}

pub fn remembering(outcome: Outcome, before: Option<u32>) -> Outcome {
    match outcome {
        Outcome::Done { mut data, picture } => {
            if let (Some(before), Some(data)) = (before, data.as_object_mut()) {
                data.insert("previous_fg_hwnd".to_owned(), json!(format!("{before:#x}")));
            }
            Outcome::Done { data, picture }
        }
        failed @ Outcome::Failed { .. } => failed,
    }
}
