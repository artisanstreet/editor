#[must_use]
pub fn quoted(selection: &str) -> Option<String> {
    let lines: Vec<&str> = selection.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|line| !line.is_empty())?;
    let last = lines.iter().rposition(|line| !line.is_empty())?;
    Some(
        lines[first..=last]
            .iter()
            .map(|line| {
                if line.is_empty() {
                    ">".to_owned()
                } else {
                    format!("> {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

#[must_use]
pub fn appended(draft: &str, selection: &str) -> Option<String> {
    let quote = quoted(selection)?;
    let kept = draft.trim_end();
    Some(if kept.is_empty() {
        format!("{quote}\n\n")
    } else {
        format!("{kept}\n\n{quote}\n\n")
    })
}
