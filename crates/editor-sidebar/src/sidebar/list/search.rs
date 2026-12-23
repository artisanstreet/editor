use std::ops::Range;

pub(super) fn words(query: &str) -> Vec<&str> {
    query.split_whitespace().collect()
}

pub(super) fn matches(
    words: &[&str],
    titles: &[&str],
    labels: &[&str],
) -> Vec<Option<Vec<Range<usize>>>> {
    use neo_frizbee::{Config, match_list, match_list_indices};
    let config = Config {
        max_typos: Some(0),
        sort: false,
        ..Config::default()
    };
    let mut hits = vec![0_usize; titles.len()];
    let mut bytes: Vec<Vec<usize>> = vec![Vec::new(); titles.len()];
    for word in words {
        let mut found = vec![false; titles.len()];
        for hit in match_list_indices(word, titles, &config) {
            let row = hit.index as usize;
            found[row] = true;
            bytes[row].extend(hit.indices);
        }
        for hit in match_list(word, labels, &config) {
            found[hit.index as usize] = true;
        }
        for (hits, found) in hits.iter_mut().zip(found) {
            *hits += usize::from(found);
        }
    }
    hits.into_iter()
        .zip(bytes)
        .zip(titles)
        .map(|((hits, bytes), title)| (hits == words.len()).then(|| marked(title, bytes)))
        .collect()
}

fn marked(title: &str, mut bytes: Vec<usize>) -> Vec<Range<usize>> {
    bytes.sort_unstable();
    bytes.dedup();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for byte in bytes {
        let start = (0..=byte)
            .rev()
            .find(|at| title.is_char_boundary(*at))
            .unwrap_or(0);
        let end = (byte + 1..=title.len())
            .find(|at| title.is_char_boundary(*at))
            .unwrap_or(title.len());
        match ranges.last_mut() {
            Some(last) if start <= last.end => last.end = last.end.max(end),
            _ => ranges.push(start..end),
        }
    }
    ranges
}
