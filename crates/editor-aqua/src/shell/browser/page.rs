const QUERY_LIMIT: usize = 2000;

#[must_use]
pub(super) fn search_query(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(QUERY_LIMIT)
        .collect()
}

#[must_use]
pub(super) fn search_page(text: &str) -> String {
    let query = search_query(text);
    let query = percent_encoding::utf8_percent_encode(&query, percent_encoding::NON_ALPHANUMERIC);
    format!("https://www.google.com/search?q={query}")
}
