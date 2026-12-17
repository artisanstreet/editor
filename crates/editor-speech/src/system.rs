use std::sync::OnceLock;

use crate::{Evidence, Language};

#[cfg(all(unix, not(target_vendor = "apple")))]
mod linux;
#[cfg(windows)]
mod windows;

#[derive(Debug, Default)]
struct Ranked(Vec<Language>);

impl Ranked {
    fn push(&mut self, language: Language) {
        if !self.0.contains(&language) {
            self.0.push(language);
        }
    }

    fn extend_tags<'a>(&mut self, tags: impl IntoIterator<Item = &'a str>) {
        for tag in tags {
            if let Some(language) = Language::from_tag(tag) {
                self.push(language);
            }
        }
    }

    fn evidence(self, make: impl Fn(Language, u8) -> Evidence) -> impl Iterator<Item = Evidence> {
        self.0
            .into_iter()
            .zip(0..=u8::MAX)
            .map(move |(language, rank)| make(language, rank))
    }
}

#[derive(Debug, Default)]
struct Probe {
    languages: Ranked,
    format: Option<Language>,
    keyboards: Ranked,
}

impl Probe {
    fn evidence(self) -> Vec<Evidence> {
        self.languages
            .evidence(|language, rank| Evidence::SystemLanguage { language, rank })
            .chain(self.format.map(Evidence::RegionalFormat))
            .chain(
                self.keyboards
                    .evidence(|language, rank| Evidence::Keyboard { language, rank }),
            )
            .collect()
    }
}

fn probe() -> Probe {
    let mut probe = Probe::default();
    let locales: Vec<String> = sys_locale::get_locales().collect();
    probe
        .languages
        .extend_tags(locales.iter().map(String::as_str));
    #[cfg(windows)]
    windows::probe(&mut probe);
    #[cfg(all(unix, not(target_vendor = "apple")))]
    linux::probe(&mut probe);
    probe
}

pub fn evidence() -> &'static [Evidence] {
    static EVIDENCE: OnceLock<Vec<Evidence>> = OnceLock::new();
    EVIDENCE.get_or_init(|| probe().evidence())
}
