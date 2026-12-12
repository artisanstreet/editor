#[must_use]
pub(crate) fn title_of(title: Option<&str>) -> &str {
    title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("New thread")
}
