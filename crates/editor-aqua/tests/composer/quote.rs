use editor_aqua::composer::quote::{appended, quoted};

#[test]
fn a_selection_becomes_a_block_quote_without_its_surrounding_blank_lines() {
    assert_eq!(
        quoted("\n\nFix the ramp first,  \r\n\r\nthen re-capture.\n\n").as_deref(),
        Some("> Fix the ramp first,\n>\n> then re-capture.")
    );
    assert_eq!(quoted(" \n\t\n"), None);
}

#[test]
fn a_quote_follows_the_draft_after_a_blank_line_and_leaves_room_to_reply() {
    assert_eq!(appended("", "the ramp").as_deref(), Some("> the ramp\n\n"));
    assert_eq!(
        appended("Look at this:\n\n", "the ramp").as_deref(),
        Some("Look at this:\n\n> the ramp\n\n")
    );
    assert_eq!(appended("Keep me", "  \n"), None);
}
