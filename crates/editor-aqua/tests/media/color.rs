use editor_aqua::ui::media::color::{color_copy_entries, color_ranges, parse};

#[test]
fn prose_and_code_find_colors_without_interpreting_issue_numbers() {
    let text = "Emerald #10B981, rgb(255 0 0 / 50%) and #502; code #333";
    let code = text.find("#333").unwrap();
    let values: Vec<_> = color_ranges(text, std::slice::from_ref(&(code..code + 4)))
        .into_iter()
        .map(|range| {
            text.get(range)
                .expect("the test text slices on a char boundary")
        })
        .collect();
    assert_eq!(values, ["#10B981", "rgb(255 0 0 / 50%)", "#333"]);
    assert_eq!(
        color_ranges("foorgb(1 2 3), &#123; and page#abcdef0", &[]),
        <[std::ops::Range<usize>; 0]>::default()
    );
}

#[test]
fn color_notations_preserve_transparency_and_convert_wide_gamut() {
    assert!(parse("color(display-p3 1 0 0)").unwrap().r > 1.0);
    let entries = color_copy_entries(" rgb(255 0 0 / 50%) ");
    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.label.as_str(), entry.text.as_str()))
            .collect::<Vec<_>>(),
        [
            ("Copy Value", "rgb(255 0 0 / 50%)"),
            ("Copy as HEX", "#ff000080"),
            ("Copy as RGB", "rgb(255 0 0 / 0.5)"),
            ("Copy as HSL", "hsl(0 100% 50% / 0.5)"),
            ("Copy as OKLCH", "oklch(0.628 0.258 29.2 / 0.5)"),
            ("Copy as OKLab", "oklab(0.628 0.225 0.126 / 0.5)"),
            (
                "Copy as Display P3",
                "color(display-p3 0.917 0.2 0.139 / 0.5)"
            )
        ]
    );
}
