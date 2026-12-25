use aqua::prelude::AquaWindowId;
use aqua_core::{NodeId, SemanticNode};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use whatlang::Lang;

pub(crate) const UNREAD: &str = "und";

struct Reading {
    text: u64,
    language: Option<&'static str>,
}

#[derive(Default)]
pub struct SpokenLanguages(RefCell<HashMap<AquaWindowId, HashMap<NodeId, Reading>>>);

impl std::fmt::Debug for SpokenLanguages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpokenLanguages").finish_non_exhaustive()
    }
}

impl SpokenLanguages {
    pub fn close(&self, window: AquaWindowId) {
        self.0.borrow_mut().remove(&window);
    }

    pub fn read<'a>(
        &self,
        window: AquaWindowId,
        nodes: impl IntoIterator<Item = &'a mut SemanticNode>,
    ) {
        let mut windows = self.0.borrow_mut();
        let readings = windows.entry(window).or_default();
        let mut current = HashMap::with_capacity(readings.len());
        for semantic in nodes {
            if semantic.language.as_deref() != Some(UNREAD) {
                continue;
            }
            let mut hasher = DefaultHasher::new();
            semantic.label.hash(&mut hasher);
            let text = hasher.finish();
            let reading = readings
                .remove(&semantic.node)
                .filter(|reading| reading.text == text)
                .unwrap_or_else(|| Reading {
                    text,
                    language: detected(&semantic.label),
                });
            semantic.language = reading.language.map(str::to_owned);
            current.insert(semantic.node, reading);
        }
        *readings = current;
    }
}

fn detected(text: &str) -> Option<&'static str> {
    whatlang::detect(text)
        .filter(whatlang::Info::is_reliable)
        .map(|info| tag(info.lang()))
}

const fn tag(lang: Lang) -> &'static str {
    match lang {
        Lang::Epo => "eo",
        Lang::Eng => "en",
        Lang::Rus => "ru",
        Lang::Cmn => "zh",
        Lang::Spa => "es",
        Lang::Por => "pt",
        Lang::Ita => "it",
        Lang::Ben => "bn",
        Lang::Fra => "fr",
        Lang::Deu => "de",
        Lang::Ukr => "uk",
        Lang::Kat => "ka",
        Lang::Ara => "ar",
        Lang::Hin => "hi",
        Lang::Jpn => "ja",
        Lang::Heb => "he",
        Lang::Yid => "yi",
        Lang::Pol => "pl",
        Lang::Amh => "am",
        Lang::Jav => "jv",
        Lang::Kor => "ko",
        Lang::Nob => "nb",
        Lang::Dan => "da",
        Lang::Swe => "sv",
        Lang::Fin => "fi",
        Lang::Tur => "tr",
        Lang::Nld => "nl",
        Lang::Hun => "hu",
        Lang::Ces => "cs",
        Lang::Ell => "el",
        Lang::Bul => "bg",
        Lang::Bel => "be",
        Lang::Mar => "mr",
        Lang::Kan => "kn",
        Lang::Ron => "ro",
        Lang::Slv => "sl",
        Lang::Hrv => "hr",
        Lang::Srp => "sr",
        Lang::Mkd => "mk",
        Lang::Lit => "lt",
        Lang::Lav => "lv",
        Lang::Est => "et",
        Lang::Tam => "ta",
        Lang::Vie => "vi",
        Lang::Urd => "ur",
        Lang::Tha => "th",
        Lang::Guj => "gu",
        Lang::Uzb => "uz",
        Lang::Pan => "pa",
        Lang::Aze => "az",
        Lang::Ind => "id",
        Lang::Tel => "te",
        Lang::Pes => "fa",
        Lang::Mal => "ml",
        Lang::Ori => "or",
        Lang::Mya => "my",
        Lang::Nep => "ne",
        Lang::Sin => "si",
        Lang::Khm => "km",
        Lang::Tuk => "tk",
        Lang::Aka => "ak",
        Lang::Zul => "zu",
        Lang::Sna => "sn",
        Lang::Afr => "af",
        Lang::Lat => "la",
        Lang::Slk => "sk",
        Lang::Cat => "ca",
        Lang::Tgl => "tl",
        Lang::Hye => "hy",
        Lang::Cym => "cy",
    }
}

#[cfg(test)]
#[path = "../../../tests/markdown/language.rs"]
mod tests;
