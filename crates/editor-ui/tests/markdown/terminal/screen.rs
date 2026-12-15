use super::*;

fn screen_after(chunks: &[&[u8]]) -> TerminalScreen {
    let mut screen = TerminalScreen::new();
    for chunk in chunks {
        screen.feed(chunk);
    }
    screen
}

#[test]
fn a_joined_emoji_split_across_chunks_takes_one_wide_column() {
    let emoji = "👩\u{200d}💻".as_bytes();
    let (head, tail) = emoji.split_at(5);
    let screen = screen_after(&[head, tail, b"X\x1b[3GY"]);
    assert_eq!(
        screen.plain_text(),
        "👩\u{200d}💻Y",
        "column 3 is the cell right after the emoji"
    );
}

#[test]
fn a_flag_and_a_skin_tone_each_take_one_wide_column() {
    let screen = screen_after(&[
        "🇳".as_bytes(),
        "🇴".as_bytes(),
        "👍".as_bytes(),
        "🏽".as_bytes(),
        b"ab\x1b[5G!",
    ]);
    assert_eq!(screen.plain_text(), "🇳🇴👍🏽!b");
}

#[test]
fn erasing_from_the_second_half_of_a_wide_character_erases_all_of_it() {
    let screen = screen_after(&["a界".as_bytes(), b"\x1b[3G\x1b[K"]);
    assert_eq!(screen.plain_text().trim_end(), "a");
}

#[test]
fn erasing_up_to_the_first_half_of_a_wide_character_keeps_later_columns_in_place() {
    let screen = screen_after(&["a界b".as_bytes(), b"\x1b[2G\x1b[1K"]);
    assert_eq!(screen.plain_text(), "   b");
}

#[test]
fn long_output_keeps_the_suffix_and_applies_cursor_moves_at_the_written_column() {
    let line = format!(
        "All checks passed  {}\x1b[4300D[checksum]",
        ".".repeat(4500)
    );
    let mut screen = screen_after(&[line.as_bytes()]);
    let prefix = format!("All checks passed  {}", ".".repeat(200));
    assert_eq!(
        screen.plain_text(),
        format!("{prefix}[checksum]{}", ".".repeat(4290))
    );
    screen.feed(b"\x1b[4519G!\tDone\n");
    assert!(screen.plain_text().ends_with("! Done"));
    screen.feed(b"\x1b[1A\x1b[4500G\x1b[K");
    assert_eq!(screen.plain_text().len(), 4499);
}

#[test]
fn scrollback_remains_readable_and_copyable_across_large_feeds_until_explicit_reset() {
    let output = (1..=6000)
        .map(|n| format!("Step {n:04} checked every required input"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut screen = TerminalScreen::new();
    for chunk in output.as_bytes().chunks(4093) {
        screen.feed(chunk);
    }
    assert_eq!(screen.line_count(), 6000);
    assert!(screen.line(0).unwrap().text.starts_with("Step 0001"));
    assert!(screen.line(5999).unwrap().text.starts_with("Step 6000"));
    assert_eq!(screen.plain_text(), output);
    screen.feed(b"\x1b[5500;1HUpdated\x1b[K");
    assert_eq!(screen.line(5499).unwrap().text, "Updated");
    screen.feed(b"\x1bcRestarted");
    assert_eq!(screen.cleared_line_count(), 6000);
    assert_eq!(screen.plain_text(), "Restarted");
}

#[test]
fn revisiting_styled_rows_preserves_unicode_columns_and_the_current_pen() {
    let mut screen = screen_after(&[
        "\x1b[31ma👩‍💻\x1b[0m--\x1b[1mend\x1b[0m\n".as_bytes(),
        b"next\x1b7\x1b[4m\x1b[1;4H!",
    ]);
    assert_eq!(screen.plain_text(), "a👩‍💻!-end\nnext");
    screen.feed(b"\x1b8.");
    let row = screen.line(0).unwrap();
    assert_eq!(row.runs.len(), 3);
    assert_eq!(row.text.get(row.runs[0].range.clone()).unwrap(), "a👩‍💻");
    assert!(row.runs[0].style.fg.is_some());
    assert!(row.runs[1].style.underline);
    assert!(row.runs[2].style.bold);
    assert_eq!(row.text.get(row.runs[2].range.clone()).unwrap(), "end");
    let next = screen.line(1).unwrap();
    assert_eq!(next.text, "next.");
    assert!(next.runs[0].style.underline);
}

#[test]
fn absolute_cursor_positioning_can_fill_gaps_and_extend_clusters_beyond_the_old_edge() {
    let combined = format!("a{}", "\u{0300}".repeat(16));
    let data = format!("\x1b[601;5000H{combined}❤️!\x1b[601;5003H?");
    let screen = screen_after(&[data.as_bytes()]);
    assert_eq!(screen.line_count(), 601);
    assert_eq!(
        screen.line(600).unwrap().text,
        format!("{}{combined}❤️?", " ".repeat(4999))
    );
}
