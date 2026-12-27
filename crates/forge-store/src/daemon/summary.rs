use super::SUMMARY_BYTES;

enum Word {
    Between,
    Inside { previous: usize },
    Truncated,
}

struct Summary {
    text: String,
    word: Word,
    limit: usize,
}

impl Summary {
    fn new(bytes: usize, limit: usize) -> Self {
        Self {
            text: String::with_capacity(bytes.min(limit.saturating_add(1 + char::MAX.len_utf8()))),
            word: Word::Between,
            limit,
        }
    }

    fn push(&mut self, chunk: &str) {
        if matches!(self.word, Word::Truncated) {
            return;
        }
        for ch in chunk.chars() {
            if ch.is_whitespace() {
                self.word = Word::Between;
                continue;
            }
            let previous = match self.word {
                Word::Truncated => {
                    unreachable!("invariant: a truncated summary stops accepting words")
                }
                Word::Between => {
                    let previous = self.text.len();
                    if previous > 0 {
                        self.text.push(' ');
                    }
                    self.word = Word::Inside { previous };
                    previous
                }
                Word::Inside { previous } => previous,
            };
            self.text.push(ch);
            if self.text.len() > self.limit || (previous == 0 && self.text.len() == self.limit) {
                let end = if previous == 0 {
                    self.text.floor_char_boundary(self.limit)
                } else {
                    previous
                };
                self.text.truncate(end);
                self.text.push('…');
                self.word = Word::Truncated;
                break;
            }
        }
    }
}

pub fn compact(text: &str, limit: usize) -> String {
    let mut summary = Summary::new(text.len(), limit);
    summary.push(text);
    summary.text
}

pub(super) fn stored(
    conn: &rusqlite::Connection,
    source: &artisan_api::ContentRef,
) -> Result<String, crate::ContentError> {
    crate::content::read_stored(
        conn,
        source,
        |bytes| Summary::new(bytes, SUMMARY_BYTES),
        Summary::push,
    )
    .map(|summary| summary.text)
}
