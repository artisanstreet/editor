use super::named;
use serde_json::{Value, json};

fn sent(arguments: &Value, owner: Option<i64>) -> Value {
    serde_json::from_str(&named(&arguments.to_string(), |_| owner)).expect("arguments stay JSON")
}

#[test]
fn a_window_that_gets_the_front_back_is_named_with_the_process_that_owns_it() {
    let asked = json!({ "pid": 0, "window_id": 196_784 });
    assert_eq!(sent(&asked, Some(1872))["pid"], 1872);
    assert_eq!(sent(&asked, None), asked);
}

#[test]
fn a_process_that_was_already_named_stays() {
    let asked = json!({ "pid": 41, "window_id": 196_784 });
    assert_eq!(sent(&asked, Some(1872)), asked);
}
