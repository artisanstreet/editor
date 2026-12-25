#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::{focused, owner};
#[cfg(windows)]
pub use windows::owner;

#[cfg(target_os = "macos")]
use crate::wire::Outcome;
use serde_json::{Value, json};

pub fn named(arguments: &str, owner: impl Fn(u32) -> Option<i64>) -> String {
    let Ok(mut asked) = serde_json::from_str::<Value>(arguments) else {
        return arguments.to_owned();
    };
    let owner = asked
        .get("window_id")
        .and_then(Value::as_u64)
        .and_then(|window| u32::try_from(window).ok())
        .and_then(owner);
    if let (Some(0), Some(owner)) = (asked.get("pid").and_then(Value::as_i64), owner) {
        asked["pid"] = json!(owner);
    }
    asked.to_string()
}

#[cfg(target_os = "macos")]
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

#[cfg(test)]
#[path = "../tests/front.rs"]
mod tests;
