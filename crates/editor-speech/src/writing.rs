use std::collections::BTreeMap;

use whatlang::{Detector, Lang};

use crate::{Evidence, Language};

const MIN_WORDS: usize = 3;
const MAX_WORDS_WEIGHT: u8 = 12;
const MIN_CONFIDENCE: f64 = 0.15;
const MIN_SHARE: f64 = 0.1;

const COMMON: [Lang; 12] = [
    Lang::Eng,
    Lang::Spa,
    Lang::Fra,
    Lang::Deu,
    Lang::Por,
    Lang::Ita,
    Lang::Rus,
    Lang::Cmn,
    Lang::Jpn,
    Lang::Kor,
    Lang::Ara,
    Lang::Hin,
];

fn detector(hints: &[Language]) -> Detector {
    let mut allowed: Vec<Lang> = COMMON.to_vec();
    allowed.extend(hints.iter().copied().filter_map(Language::to_whatlang));
    allowed.sort_by_key(Lang::code);
    allowed.dedup();
    Detector::with_allowlist(allowed)
}

#[must_use]
pub fn evidence<'a>(
    samples: impl IntoIterator<Item = &'a str>,
    hints: &[Language],
) -> Vec<Evidence> {
    let detector = detector(hints);
    let mut weights: BTreeMap<Language, f64> = BTreeMap::new();
    let mut counted: u16 = 0;
    for sample in samples {
        let words = sample.split_whitespace().count();
        if words < MIN_WORDS {
            continue;
        }
        let Some(info) = detector.detect(sample) else {
            continue;
        };
        if info.confidence() < MIN_CONFIDENCE {
            continue;
        }
        let Some(language) = Language::from_whatlang(info.lang()) else {
            continue;
        };
        let words =
            u8::try_from(words).map_or(MAX_WORDS_WEIGHT, |words| words.min(MAX_WORDS_WEIGHT));
        let weight = weights.entry(language).or_default();
        *weight = f64::from(words).mul_add(info.confidence(), *weight);
        counted = counted.saturating_add(1);
    }
    let total: f64 = weights.values().sum();
    weights
        .into_iter()
        .map(|(language, weight)| (language, weight / total))
        .filter(|(_, share)| *share >= MIN_SHARE)
        .map(|(language, share)| Evidence::Writing {
            language,
            share,
            samples: counted,
        })
        .collect()
}
