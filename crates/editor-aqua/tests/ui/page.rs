use editor_aqua::ui::page::preview_lines;

#[test]
fn preview_bounds_utf8_and_lines() {
    let long = "🎨".repeat(100_000);
    let shown = preview_lines(&long);
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0].len(), 4096);
    assert_eq!(shown[1], "…");
    let lines = "first\n".repeat(100_000);
    let shown = preview_lines(&lines);
    assert_eq!(shown.len(), 9);
    assert_eq!(shown.last().unwrap(), "…");
    let blank = preview_lines(" \n\t");
    assert_eq!(blank.len(), 1);
    assert!(!blank[0].trim().is_empty());
    assert_eq!(preview_lines("a\nb"), ["a", "b"]);
}

#[test]
fn preview_keeps_a_combining_mark_with_its_base() {
    let text = format!("ab{}", "e\u{301}".repeat(5_000));
    let shown = preview_lines(&text);
    assert!(shown[0].ends_with("e\u{301}"));
    assert_eq!(shown.last().unwrap(), "…");
}
