use super::{Statistics, best, varints};
use crate::recall::{RecallScope, indexed_words, phrase};
use rusqlite::Connection;

const VOCABULARY: [&str; 9] = [
    "heron",
    "Heron",
    "aaaa",
    "SMØR",
    "grey",
    "ΣΊΣΥΦΟΣ",
    "Straße",
    "heronheron",
    "x",
];
const KINDS: [&str; 5] = ["user", "tool", "plan", "error", "assistant"];

fn corpus() -> Connection {
    let conn = Connection::open_in_memory().expect("open the database");
    conn.execute_batch(include_str!("corpus.sql"))
        .expect("create the search tables");
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut dice = |sides: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 33).expect("31 bits fit in usize") % sides
    };
    for row in 1..=300_i64 {
        let mut words = |most: usize, join: &str| {
            (0..dice(most))
                .map(|_| VOCABULARY[dice(VOCABULARY.len())])
                .collect::<Vec<_>>()
                .join(join)
        };
        let (text, paths) = (words(40, " "), words(4, "/"));
        let kind = KINDS[dice(KINDS.len())];
        conn.execute(
            include_str!("insert.sql"),
            rusqlite::params![row, kind, text, paths],
        )
        .expect("save a row");
        conn.execute(
            include_str!("../../../src/sql/recall/index.sql"),
            rusqlite::params![row, text, paths],
        )
        .expect("index a row");
    }
    conn
}

#[test]
fn the_first_page_ranks_hits_the_way_the_search_index_does() {
    let conn = corpus();
    for query in [
        "heron",
        "grey heron",
        "aaa",
        "smør",
        "σίσυφος grey",
        "STRASSE",
        "straße x heron",
        "heron heron",
        "grey heron grey",
        "heron grey heron",
        "grey smør heron grey smør heron grey smør heron grey",
        "heron absent grey",
    ] {
        let words = indexed_words(query);
        let phrases: Vec<String> = words.iter().map(|word| phrase(word)).collect();
        let expected: Vec<(i64, bool, f64)> = conn
            .prepare(include_str!("bm25.sql"))
            .expect("prepare the index's own ranking")
            .query_map([phrases.join(" AND ").as_str(), query], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .expect("rank with the index")
            .collect::<rusqlite::Result<_>>()
            .expect("read the index's ranking");
        let Some(statistics) = Statistics::measure(&conn, &words).expect("measure the index")
        else {
            assert!(expected.is_empty(), "{query} must have no hits");
            continue;
        };

        let ranked = best(
            &conn,
            &RecallScope::default(),
            query,
            &words,
            &statistics,
            None,
            usize::from(u16::MAX),
        )
        .expect("rank the hits");

        assert_eq!(ranked.len(), expected.len(), "{query}");
        for (place, (ours, (_, whole_query, score))) in ranked.iter().zip(&expected).enumerate() {
            assert_eq!(ours.whole_query, *whole_query, "{query}, place {place}");
            assert!(
                (ours.score - score).abs() <= score.abs() * 1e-9,
                "{query}, place {place}: {} instead of {score}",
                ours.score
            );
        }
    }
}

#[test]
fn stored_sizes_of_every_width_read_back() {
    let bytes = [
        0x05, 0x81, 0x00, 0xFF, 0xFF, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    ];
    assert_eq!(
        varints(&bytes).collect::<Vec<_>>(),
        [5, 128, 2_097_151, u64::MAX]
    );
}
