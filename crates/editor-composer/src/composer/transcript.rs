use editor_speech::voice::Reading;
use editor_ui::text::{WordBehavior, WordBoundaries};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passage {
    pub words: String,
    pub confirmed: usize,
    pub finished: bool,
}

#[derive(Debug, Default)]
pub struct Transcript {
    phrase: usize,
    passes: usize,
    shown: String,
    kept_words: usize,
}

impl Transcript {
    pub fn interrupted(&mut self) {
        self.kept_words = word_ends(&self.shown).len();
    }

    pub fn advance(&mut self, reading: &Reading) -> Vec<Passage> {
        if reading.passes == self.passes {
            return Vec::new();
        }
        self.passes = reading.passes;
        let mut passages: Vec<_> = reading
            .finished
            .iter()
            .skip(self.phrase)
            .map(|text| {
                let words = unkept(text, std::mem::take(&mut self.kept_words));
                Passage {
                    words: words.to_owned(),
                    confirmed: words.len(),
                    finished: true,
                }
            })
            .collect();
        if !passages.is_empty() {
            self.phrase = reading.finished.len();
            self.shown.clear();
        }
        if !reading.current.is_empty() {
            let agreed = agreed(&self.shown, &reading.current);
            let words = unkept(&reading.current, self.kept_words);
            passages.push(Passage {
                words: words.to_owned(),
                confirmed: agreed.saturating_sub(reading.current.len() - words.len()),
                finished: false,
            });
            self.shown.clone_from(&reading.current);
        }
        passages
    }
}

fn word_ends(text: &str) -> Vec<usize> {
    let boundaries = WordBoundaries::new(text);
    let mut ends = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let end = boundaries
            .next(text, at, WordBehavior::StopAtWordEnd)
            .max(text.ceil_char_boundary(at + 1));
        if text
            .get(at..end)
            .is_some_and(|word| word.contains(char::is_alphanumeric))
        {
            ends.push(end);
        }
        at = end;
    }
    ends
}

fn agreed(previous: &str, latest: &str) -> usize {
    let spoken = |text: &str, from: usize, to: usize| {
        text.get(from..to)
            .expect("invariant: word ends sit on char boundaries")
            .chars()
            .filter(|ch| ch.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let (mut before, mut after) = (0, 0);
    for (previous_end, latest_end) in word_ends(previous).into_iter().zip(word_ends(latest)) {
        if spoken(previous, before, previous_end) != spoken(latest, after, latest_end) {
            break;
        }
        (before, after) = (previous_end, latest_end);
    }
    after
}

fn unkept(text: &str, kept_words: usize) -> &str {
    let Some(last_kept) = kept_words.checked_sub(1) else {
        return text;
    };
    let from = word_ends(text)
        .get(last_kept)
        .copied()
        .unwrap_or(text.len());
    text.get(from..)
        .expect("invariant: word ends sit on char boundaries")
        .trim_start_matches(|ch: char| {
            ch.is_whitespace()
                || matches!(ch, ',' | '.' | ';' | ':' | '!' | '?' | '…' | '、' | '。')
        })
}
