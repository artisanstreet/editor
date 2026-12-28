use super::{RecallKind, RecallScope, Result};
use crate::error::AtStep as _;
use icu_casemap::CaseMapper;
use memchr::memmem::Finder;
use rusqlite::Connection;
use rusqlite::types::Value;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

const SATURATION: f64 = 1.2;
const LENGTH_WEIGHT: f64 = 0.75;
const PATH_WEIGHT: f64 = 0.5;
const CONVERSATION_WEIGHT: f64 = 3.0;
const LEAST_RARITY: f64 = 1e-6;
const RECENT_WORDS: usize = 8;

#[derive(Clone, Copy, Debug)]
pub struct Position {
    pub(super) whole_query: bool,
    pub(super) score: f64,
    pub(super) row: i64,
}

impl Ord for Position {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .whole_query
            .cmp(&self.whole_query)
            .then(self.score.total_cmp(&other.score))
            .then(self.row.cmp(&other.row))
    }
}

impl PartialOrd for Position {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Position {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Position {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statistics {
    rows: u64,
    tokens: u64,
    rows_with_word: Vec<u64>,
}

impl Statistics {
    pub(super) fn new(rows: u64, tokens: u64, rows_with_word: Vec<u64>) -> Option<Self> {
        (rows > 0 && rows_with_word.iter().all(|holding| *holding <= rows)).then_some(Self {
            rows,
            tokens,
            rows_with_word,
        })
    }

    pub(super) fn measure(conn: &Connection, words: &[&str]) -> Result<Option<Self>> {
        let totals: Vec<u8> = conn
            .prepare_cached(include_str!("../sql/recall/totals.sql"))
            .at("recall/totals.sql")?
            .query_row([], |row| row.get(0))
            .at("recall/totals.sql")?;
        let mut totals = varints(&totals);
        let Some(rows) = totals.next() else {
            return Ok(None);
        };
        let mut holding = conn
            .prepare_cached(include_str!("../sql/recall/rows_with_word.sql"))
            .at("recall/rows_with_word.sql")?;
        let contains_nul = words.iter().any(|word| word.contains('\0'));
        let mut rows_with_word = Vec::with_capacity(words.len());
        for (index, word) in words.iter().enumerate() {
            let start = index.saturating_sub(RECENT_WORDS);
            if let Some(offset) = words[start..index].iter().rposition(|prior| prior == word) {
                rows_with_word.push(rows_with_word[start + offset]);
                continue;
            }
            let count = holding
                .query_row([super::phrase(word)], |row| row.get::<_, u64>(0))
                .at("recall/rows_with_word.sql")?;
            if count == 0 && !contains_nul {
                return Ok(None);
            }
            rows_with_word.push(count);
        }
        Ok(Self::new(rows, totals.sum(), rows_with_word))
    }

    pub(super) fn describes(&self, words: &[&str]) -> bool {
        self.rows_with_word.len() == words.len()
    }

    fn rarity(&self, holding: u64) -> f64 {
        let without = number(self.rows - holding);
        ((without + 0.5) / (number(holding) + 0.5))
            .ln()
            .max(LEAST_RARITY)
    }
}

impl std::fmt::Display for Statistics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.rows, self.tokens)?;
        self.rows_with_word
            .iter()
            .try_for_each(|holding| write!(f, ":{holding}"))
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "row and token counts stay far below 2^53"
)]
const fn number(count: u64) -> f64 {
    count as f64
}

fn varints(mut bytes: &[u8]) -> impl Iterator<Item = u64> {
    std::iter::from_fn(move || {
        let mut value = 0;
        for place in 1..=9 {
            let (byte, rest) = bytes.split_first()?;
            bytes = rest;
            if place == 9 {
                return Some(value << 8 | u64::from(*byte));
            }
            value = value << 7 | u64::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    })
}

enum Fold {
    Ascii,
    Unicode,
}

fn fold(text: &str, folded: &mut String) -> Fold {
    folded.clear();
    if text.is_ascii() {
        folded.push_str(text);
        folded.make_ascii_lowercase();
        Fold::Ascii
    } else {
        let cases = CaseMapper::new();
        folded.extend(text.chars().map(|letter| {
            if letter.is_ascii() {
                letter.to_ascii_lowercase()
            } else {
                cases.simple_fold(letter)
            }
        }));
        Fold::Unicode
    }
}

struct Word {
    finder: Finder<'static>,
    first_letter: usize,
    rarity: f64,
}

impl Word {
    fn new(word: &str, rarity: f64) -> Self {
        let mut folded = String::new();
        fold(word, &mut folded);
        Self {
            finder: Finder::new(folded.as_bytes()).into_owned(),
            first_letter: folded.chars().next().map_or(1, char::len_utf8),
            rarity,
        }
    }

    fn count(&self, folded: &str) -> f64 {
        let mut rest = folded.as_bytes();
        let mut count = 0;
        while let Some(at) = self.finder.find(rest) {
            count += 1;
            (_, rest) = rest.split_at(at + self.first_letter);
        }
        number(count)
    }
}

struct Candidate<'row> {
    kind: RecallKind,
    text: &'row str,
    paths: &'row str,
    tokens: u64,
}

struct Ranking {
    query: String,
    words: Vec<Word>,
    average_tokens: f64,
    text: String,
    paths: String,
    lowered: String,
}

impl Ranking {
    fn new(query: &str, words: &[&str], statistics: &Statistics) -> Self {
        Self {
            query: query.to_ascii_lowercase(),
            words: words
                .iter()
                .zip(&statistics.rows_with_word)
                .map(|(word, holding)| Word::new(word, statistics.rarity(*holding)))
                .collect(),
            average_tokens: number(statistics.tokens) / number(statistics.rows),
            text: String::new(),
            paths: String::new(),
            lowered: String::new(),
        }
    }

    fn position(&mut self, row: i64, candidate: &Candidate<'_>) -> Position {
        let lowercase = match fold(candidate.text, &mut self.text) {
            Fold::Ascii => &self.text,
            Fold::Unicode => {
                self.lowered.clear();
                self.lowered.push_str(candidate.text);
                self.lowered.make_ascii_lowercase();
                &self.lowered
            }
        };
        fold(candidate.paths, &mut self.paths);
        let length = number(candidate.tokens) / self.average_tokens;
        let damping = SATURATION * LENGTH_WEIGHT.mul_add(length, 1.0 - LENGTH_WEIGHT);
        let relevance: f64 = self
            .words
            .iter()
            .map(|word| {
                let frequency = word
                    .count(&self.paths)
                    .mul_add(PATH_WEIGHT, word.count(&self.text));
                word.rarity * (frequency * (SATURATION + 1.0) / (frequency + damping))
            })
            .sum();
        let weight = match candidate.kind {
            RecallKind::User
            | RecallKind::Assistant
            | RecallKind::Agent
            | RecallKind::Plan
            | RecallKind::Question => CONVERSATION_WEIGHT,
            RecallKind::Tool
            | RecallKind::Image
            | RecallKind::Compaction
            | RecallKind::Notice
            | RecallKind::Error => 1.0,
        };
        Position {
            whole_query: lowercase.contains(&self.query),
            score: -relevance * weight,
            row,
        }
    }
}

pub(super) fn best(
    conn: &Connection,
    scope: &RecallScope,
    query: &str,
    words: &[&str],
    statistics: &Statistics,
    after: Option<Position>,
    limit: usize,
) -> Result<Vec<Position>> {
    let step = "recall/ranked.sql";
    let phrases: Vec<String> = words.iter().map(|word| super::phrase(word)).collect();
    let (filter, scope_values) = scope.sql(3);
    let mut values = vec![
        Value::Text(phrases.join(" AND ")),
        Value::Text(format!("paths : ({})", phrases.join(" OR "))),
    ];
    values.extend(scope_values);
    let sql = include_str!("../sql/recall/ranked.sql").replace("__SCOPE__", &filter);
    let mut statement = conn.prepare(&sql).at(step)?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(values))
        .at(step)?;
    let mut ranking = Ranking::new(query, words, statistics);
    let mut best = BinaryHeap::with_capacity(limit + 1);
    while let Some(row) = rows.next().at(step)? {
        let text = |column| row.get_ref(column)?.as_str().map_err(rusqlite::Error::from);
        let sizes = row
            .get_ref(4)
            .at(step)?
            .as_blob()
            .map_err(rusqlite::Error::from)
            .at(step)?;
        let position = ranking.position(
            row.get(0).at(step)?,
            &Candidate {
                kind: row.get(1).at(step)?,
                text: text(2).at(step)?,
                paths: text(3).at(step)?,
                tokens: varints(sizes).sum(),
            },
        );
        if after.is_none_or(|after| position > after) {
            best.push(position);
            if best.len() > limit {
                best.pop();
            }
        }
    }
    Ok(best.into_sorted_vec())
}

#[cfg(test)]
#[path = "../../tests/recall/rank/unit.rs"]
mod tests;
