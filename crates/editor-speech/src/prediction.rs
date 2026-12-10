use std::collections::BTreeMap;

use crate::{Country, Language};

const ENGLISH_DISCOUNT_UNPLACED: f64 = 0.15;
const ENGLISH_DISCOUNT_FLOOR: f64 = 0.1;
const ENGLISH_DISCOUNT_SPAN: f64 = 0.25;
const FOREIGN_BOOST: f64 = 1.5;
const CORROBORATION: f64 = 0.3;
const SUPPORTING: f64 = 0.25;
const SYSTEM_WEIGHT: f64 = 3.0;
const SYSTEM_DECAY: f64 = 0.5;
const FORMAT_WEIGHT: f64 = 2.0;
const KEYBOARD_WEIGHT: f64 = 2.5;
const KEYBOARD_DECAY: f64 = 0.6;
const LOCATION_WEIGHT: f64 = 2.0;
const WRITING_WEIGHT: f64 = 3.5;
const WRITING_HALF_SATURATION: f64 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    System,
    Format,
    Keyboard,
    Location,
    Writing,
}

impl Source {
    #[must_use]
    pub const fn phrase(self) -> &'static str {
        match self {
            Self::System => "system language",
            Self::Format => "regional format",
            Self::Keyboard => "keyboard",
            Self::Location => "location",
            Self::Writing => "writing",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Evidence {
    SystemLanguage {
        language: Language,
        rank: u8,
    },
    RegionalFormat(Language),
    Keyboard {
        language: Language,
        rank: u8,
    },
    Location(Country),
    Writing {
        language: Language,
        share: f64,
        samples: u16,
    },
}

impl Evidence {
    const fn source(&self) -> Source {
        match self {
            Self::SystemLanguage { .. } => Source::System,
            Self::RegionalFormat(_) => Source::Format,
            Self::Keyboard { .. } => Source::Keyboard,
            Self::Location(_) => Source::Location,
            Self::Writing { .. } => Source::Writing,
        }
    }

    fn weights(&self) -> Vec<(Language, f64)> {
        match *self {
            Self::SystemLanguage { language, rank } => {
                vec![(language, SYSTEM_WEIGHT * SYSTEM_DECAY.powi(i32::from(rank)))]
            }
            Self::RegionalFormat(language) => vec![(language, FORMAT_WEIGHT)],
            Self::Keyboard { language, rank } => {
                vec![(
                    language,
                    KEYBOARD_WEIGHT * KEYBOARD_DECAY.powi(i32::from(rank)),
                )]
            }
            Self::Location(country) => country
                .spoken()
                .iter()
                .map(|&(language, share)| (language, LOCATION_WEIGHT * share))
                .collect(),
            Self::Writing {
                language,
                share,
                samples,
            } => {
                let samples = f64::from(samples);
                let saturation = samples / (samples + WRITING_HALF_SATURATION);
                vec![(language, WRITING_WEIGHT * share.sqrt() * saturation)]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confidence {
    Strong,
    Likely,
    Guess,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prediction {
    pub tongue: Language,
    pub confidence: Confidence,
    pub share: f64,
    pub sources: Vec<Source>,
    pub ranking: Vec<(Language, f64)>,
}

#[derive(Default)]
struct Tally {
    sources: BTreeMap<Source, f64>,
}

impl Tally {
    fn raw(&self) -> f64 {
        self.sources.values().sum()
    }

    fn supporting(&self) -> impl Iterator<Item = (Source, f64)> + '_ {
        self.sources
            .iter()
            .filter(|(_, weight)| **weight >= SUPPORTING)
            .map(|(source, weight)| (*source, *weight))
    }

    fn score(&self, language: Language) -> f64 {
        let corroborating = self
            .supporting()
            .filter(|(source, _)| language != Language::English || *source == Source::Location)
            .count()
            .saturating_sub(1);
        let corroborating = f64::from(
            u8::try_from(corroborating)
                .expect("invariant: a tally holds at most one entry per source"),
        );
        self.raw() * CORROBORATION.mul_add(corroborating, 1.0)
    }
}

type Place = &'static [(Language, f64)];

fn place(evidence: &[Evidence]) -> Option<Place> {
    evidence.iter().find_map(|item| match item {
        Evidence::Location(country) => Some(country.spoken()).filter(|spoken| !spoken.is_empty()),
        Evidence::SystemLanguage { .. }
        | Evidence::RegionalFormat(_)
        | Evidence::Keyboard { .. }
        | Evidence::Writing { .. } => None,
    })
}

fn spoken_at(place: Place, language: Language) -> Option<f64> {
    place
        .iter()
        .find(|(spoken, _)| *spoken == language)
        .map(|(_, share)| *share)
}

fn adjusted(source: Source, language: Language, weight: f64, place: Option<Place>) -> f64 {
    match (source, language, place) {
        (Source::Location, _, _) => weight,
        (_, Language::English, None) => weight * ENGLISH_DISCOUNT_UNPLACED,
        (_, Language::English, Some(place)) => {
            let english = spoken_at(place, Language::English).unwrap_or(0.0);
            weight * ENGLISH_DISCOUNT_SPAN.mul_add(english, ENGLISH_DISCOUNT_FLOOR)
        }
        (_, language, Some(place)) if spoken_at(place, language).is_none() => {
            weight * FOREIGN_BOOST
        }
        (_, _, Some(_) | None) => weight,
    }
}

#[must_use]
pub fn predict(evidence: &[Evidence]) -> Option<Prediction> {
    let place = place(evidence);
    let mut tallies: BTreeMap<Language, Tally> = BTreeMap::new();
    for item in evidence {
        let source = item.source();
        for (language, weight) in item.weights() {
            *tallies
                .entry(language)
                .or_default()
                .sources
                .entry(source)
                .or_default() += adjusted(source, language, weight, place);
        }
    }
    let scored: Vec<(Language, f64, &Tally)> = tallies
        .iter()
        .map(|(language, tally)| (*language, tally.score(*language), tally))
        .filter(|(_, score, _)| *score > 0.0)
        .collect();
    let total: f64 = scored.iter().map(|(_, score, _)| score).sum();
    let mut ranking: Vec<(Language, f64, &Tally)> = scored
        .into_iter()
        .map(|(language, score, tally)| (language, score / total, tally))
        .collect();
    ranking.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| left.0.cmp(&right.0))
    });
    let &(tongue, share, tally) = ranking.first()?;
    let mut sources: Vec<(Source, f64)> = tally.supporting().collect();
    sources.sort_by(|left, right| right.1.total_cmp(&left.1).then(left.0.cmp(&right.0)));
    let confidence = match (share, sources.len()) {
        (share, supporting) if share >= 0.6 && supporting >= 2 => Confidence::Strong,
        (share, _) if share >= 0.4 => Confidence::Likely,
        _ => Confidence::Guess,
    };
    Some(Prediction {
        tongue,
        confidence,
        share,
        sources: sources.into_iter().map(|(source, _)| source).collect(),
        ranking: ranking
            .into_iter()
            .map(|(language, share, _)| (language, share))
            .collect(),
    })
}
