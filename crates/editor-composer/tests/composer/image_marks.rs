use super::{drawn, mark, only_lists_images, written};

#[test]
fn a_message_names_each_image_where_it_was_pasted() {
    let (first, second) = (mark(40), mark(41));
    assert_eq!(
        written(
            &format!("Make {second} look like {first}, then{first}stop"),
            &[first, second]
        ),
        "Make [Image 2] look like [Image 1], then [Image 1] stop"
    );
}

#[test]
fn neighbouring_marks_never_turn_into_markdown_links() {
    let (first, second) = (mark(1), mark(2));
    assert_eq!(
        written(&format!("{first}{second}(see)"), &[first, second]),
        "[Image 1] [Image 2] (see)"
    );
}

#[test]
fn marks_of_images_that_are_not_sent_leave_no_name_behind() {
    assert_eq!(written(&format!("a {}b", mark(9)), &[mark(3)]), "a b");
}

#[test]
fn a_restored_message_draws_only_names_of_images_it_holds() {
    let only = mark(7);
    assert_eq!(
        drawn(
            "[Image 1] and [Image 2], [Image 01], [Image 0]",
            &[Some(only)]
        ),
        format!("{only} and [Image 2], [Image 01], [Image 0]")
    );
}

#[test]
fn a_message_of_nothing_but_its_images_in_order_needs_no_text() {
    assert!(only_lists_images("[Image 1] \n[Image 2]", 2));
    assert!(!only_lists_images("[Image 2] [Image 1]", 2));
    assert!(!only_lists_images("[Image 1] here", 1));
    assert!(!only_lists_images("", 0));
}
