use super::*;

#[test]
fn small_wheel_steps_add_up_to_whole_lines_in_both_directions() {
    let mut notches = Notches::default();
    let lines: Vec<_> = [50, 50, 50, -30, -120]
        .into_iter()
        .map(|step| notches.lines(0, step).1)
        .collect();
    assert_eq!(lines, [0, 0, 1, 0, -1]);
}

#[test]
fn long_text_is_split_without_breaking_a_character() {
    let text = format!("{}😀é", "a".repeat(19));
    let pieces = typed_pieces(&text);
    assert_eq!(pieces.iter().map(Vec::len).collect::<Vec<_>>(), [19, 3]);
    assert_eq!(String::from_utf16(&pieces.concat()).unwrap(), text);
}

#[test]
fn both_command_keys_keep_the_modifier_until_the_last_is_released() {
    let command = CGEventFlags::MaskCommand.0;
    assert_ne!(flags_for(&[55, 54]).0 & command, 0);
    assert_ne!(flags_for(&[54]).0 & command, 0);
    assert_eq!(flags_for(&[0, 56]).0 & command, 0);
}
