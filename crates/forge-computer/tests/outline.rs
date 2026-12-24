use super::{Content, Coverage, Outline, Places, RawWindow, Ref, Refs};
use serde_json::{Value, json};

fn element(index: u64, role: &str, label: &str, parent: Option<u64>) -> Value {
    json!({
        "element_index":index,"role":role,"label":label,"parent_index":parent,
        "element_token":format!("t{index}"),"frame":{"x":0,"y":index * 20,"w":50,"h":18}
    })
}

fn read(elements: &[Value], texts: &[Value], refs: &mut Refs) -> Outline {
    let raw: RawWindow = serde_json::from_value(json!({"elements":elements,"observations":texts}))
        .expect("a window");
    Outline::read(raw, refs)
}

fn found(outline: &Outline, words: &str) -> Ref {
    let text = outline.render(Some(words), 100);
    let line = text.lines().last().expect("a line");
    let (_, after) = line.split_once('[').expect("a ref");
    let (id, _) = after.split_once(']').expect("a ref");
    id.parse().expect("a ref")
}

#[test]
fn refs_survive_a_reread_that_moves_elements() {
    let mut refs = Refs::default();
    let window = element(0, "AXWindow", "Notes", None);
    let before = read(
        &[window.clone(), element(1, "AXButton", "Save", Some(0))],
        &[],
        &mut refs,
    );
    let save = found(&before, "save");
    let after = read(
        &[
            window,
            element(1, "AXButton", "New", Some(0)),
            element(2, "AXButton", "Save", Some(0)),
        ],
        &[],
        &mut refs,
    );
    assert_eq!(found(&after, "save"), save);
    assert_eq!(after.find(save).expect("still there").token, "t2");
    assert_ne!(found(&after, "new"), save);
}

#[test]
fn a_ref_never_moves_to_another_of_several_equal_elements() {
    let mut refs = Refs::default();
    let window = element(0, "window", "List", None);
    let three = read(
        &[
            window.clone(),
            element(1, "button", "Delete", Some(0)),
            element(2, "button", "Delete", Some(0)),
            element(3, "button", "Delete", Some(0)),
        ],
        &[],
        &mut refs,
    );
    let last = found(&three, "delete");
    let two = read(
        &[
            window,
            element(1, "button", "Delete", Some(0)),
            element(2, "button", "Delete", Some(0)),
        ],
        &[],
        &mut refs,
    );
    assert!(
        two.find(last).is_none(),
        "a removed row's ref must not point at its neighbour"
    );
}

#[test]
fn changes_name_what_is_new_altered_and_gone() {
    let mut refs = Refs::default();
    let window = element(0, "window", "Mail", None);
    let mut field = element(1, "text field", "To", Some(0));
    let gone = element(2, "button", "Draft", Some(0));
    let before = read(&[window.clone(), field.clone(), gone], &[], &mut refs);
    field["value"] = json!("ada");
    let after = read(
        &[window, field, element(2, "button", "Sent", Some(0))],
        &[json!({"role":"static text","label":"Delivered","parent_index":0})],
        &mut refs,
    );
    let changes = after.changes(&before);
    let starts: Vec<String> = changes
        .iter()
        .map(|line| line.split(" [").next().expect("a line").to_owned())
        .collect();
    assert_eq!(
        starts,
        [
            "~ text field \"To\"",
            "+ button \"Sent\"",
            "+ text \"Delivered\"",
            "- button \"Draft\""
        ]
    );
}

#[test]
fn passwords_never_reach_the_agent() {
    let mut refs = Refs::default();
    let mut field = element(1, "text field", "Password", Some(0));
    field["value"] = json!("hunter2");
    field["is_password"] = json!(true);
    let outline = read(
        &[element(0, "window", "Sign in", None), field],
        &[],
        &mut refs,
    );
    assert!(!outline.render(None, 100).contains("hunter2"));
    let id = found(&outline, "password");
    assert_eq!(
        outline.find(id).expect("the field").content,
        Some(Content::Hidden)
    );
}

#[test]
fn a_query_keeps_what_holds_the_match_and_nothing_else() {
    let mut refs = Refs::default();
    let outline = read(
        &[
            element(0, "window", "Files", None),
            element(1, "list", "Recent", Some(0)),
            element(2, "list item", "Report", Some(1)),
            element(3, "list item", "Photo", Some(1)),
        ],
        &[],
        &mut refs,
    );
    let text = outline.render(Some("report|missing"), 100);
    assert!(text.contains("Recent") && text.contains("Report"), "{text}");
    assert!(!text.contains("Photo"), "{text}");
}

#[test]
fn text_appears_where_a_person_reads_it() {
    let mut refs = Refs::default();
    let outline = read(
        &[
            element(0, "window", "Form", None),
            element(1, "text field", "First", Some(0)),
            element(3, "text field", "Second", Some(0)),
        ],
        &[
            json!({"role":"label","label":"Between","parent_index":0,"frame":{"x":0,"y":40,"w":50,"h":18}}),
        ],
        &mut refs,
    );
    let text = outline.render(None, 100);
    let at = |words: &str| text.find(words).expect("on the outline");
    assert!(
        at("First") < at("Between") && at("Between") < at("Second"),
        "{text}"
    );
}

#[test]
fn a_row_named_only_by_its_text_can_be_found_and_keeps_its_ref_when_rows_move() {
    let mut refs = Refs::default();
    let row = |index: u64| json!({"element_index":index,"role":"list item","parent_index":0,"element_token":format!("t{index}")});
    let words =
        |text: &str, parent: u64| json!({"role":"label","label":text,"parent_index":parent});
    let window = element(0, "window", "Mail", None);
    let before = read(
        &[window.clone(), row(1), row(2)],
        &[words("Ada", 1), words("Grace", 2), words("Unread", 2)],
        &mut refs,
    );
    let grace = found(&before, "list item \"grace");
    let text = before.render(None, 100);
    assert_eq!(text.matches("Grace").count(), 1, "{text}");
    assert!(text.contains("text \"Unread\""), "{text}");
    let after = read(
        &[window, row(1), row(2)],
        &[words("Grace", 1), words("Ada", 2)],
        &mut refs,
    );
    assert_eq!(after.find(grace).expect("still there").token, "t1");
}

#[test]
fn positions_that_all_name_the_same_corner_are_not_used_to_aim() {
    let at = |index: u64, x: f64| {
        json!({
            "element_index":index,"role":"button","label":format!("b{index}"),"parent_index":0,
            "element_token":format!("t{index}"),"frame":{"x":x,"y":56,"w":40 + index,"h":20},
            "screenshot_frame":{"x":x - 5.0,"y":0,"w":40 + index,"h":20}
        })
    };
    let window = element(0, "window", "Form", None);
    let mut refs = Refs::default();
    let broken = read(
        &[window.clone(), at(1, 5.0), at(2, 5.0), at(3, 5.0)],
        &[],
        &mut refs,
    );
    assert_eq!(broken.places(), Places::Withheld);
    let second = found(&broken, "b2");
    assert_eq!(broken.find(second).expect("still there").area, None);
    let row = read(
        &[window, at(1, 5.0), at(2, 60.0), at(3, 120.0)],
        &[],
        &mut refs,
    );
    assert_eq!(row.places(), Places::Known);
    assert!(row.find(second).expect("still there").area.is_some());
}

#[test]
fn a_cut_off_tree_says_so() {
    let raw: RawWindow =
        serde_json::from_value(json!({"elements":[],"truncated":true})).expect("a window");
    assert_eq!(
        Outline::read(raw, &mut Refs::default()).coverage(),
        Coverage::Partial
    );
}
