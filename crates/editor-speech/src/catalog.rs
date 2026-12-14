use crate::Language;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lab {
    Cohere,
    Moondream,
    OpenAi,
}

impl Lab {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cohere => "Cohere",
            Self::Moondream => "Moondream",
            Self::OpenAi => "OpenAI",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Only(&'static [Language]),
    AllExcept(&'static [Language]),
}

impl Coverage {
    #[must_use]
    pub fn supports(self, language: Language) -> bool {
        match self {
            Self::Only(languages) => languages.contains(&language),
            Self::AllExcept(missing) => !missing.contains(&language),
        }
    }

    #[must_use]
    pub fn count(self) -> usize {
        match self {
            Self::Only(languages) => languages.len(),
            Self::AllExcept(missing) => Language::ALL.len() - missing.len(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelId {
    CohereNano,
    ParakeetUltra,
    WhisperLargeV3Turbo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: ModelId,
    pub name: &'static str,
    pub lab: Lab,
    pub slug: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub coverage: Coverage,
    pub sha256: &'static str,
}

const PARAKEET: &[Language] = &[
    Language::Bulgarian,
    Language::Croatian,
    Language::Czech,
    Language::Danish,
    Language::Dutch,
    Language::English,
    Language::Estonian,
    Language::Finnish,
    Language::French,
    Language::German,
    Language::Greek,
    Language::Hungarian,
    Language::Italian,
    Language::Latvian,
    Language::Lithuanian,
    Language::Maltese,
    Language::Polish,
    Language::Portuguese,
    Language::Romanian,
    Language::Russian,
    Language::Slovak,
    Language::Slovenian,
    Language::Spanish,
    Language::Swedish,
    Language::Ukrainian,
];

const COHERE: &[Language] = &[
    Language::Arabic,
    Language::German,
    Language::Greek,
    Language::English,
    Language::Spanish,
    Language::French,
    Language::Italian,
    Language::Japanese,
    Language::Korean,
    Language::Dutch,
    Language::Polish,
    Language::Portuguese,
    Language::Vietnamese,
    Language::Chinese,
];

pub const MODELS: [Model; 3] = [
    Model {
        id: ModelId::CohereNano,
        name: "Cohere Transcribe 2 Nano",
        lab: Lab::Cohere,
        slug: "cohere-transcribe-2.0-nano",
        file: "cohere-transcribe-2.0-nano-Q8_0.gguf",
        bytes: 527_797_280,
        coverage: Coverage::Only(COHERE),
        sha256: "2afb16bce03e75f2c25aefc3dbc0eaba8734a98a6ddb3bba50147d6b6fcbcd89",
    },
    Model {
        id: ModelId::ParakeetUltra,
        name: "Parakeet Ultra",
        lab: Lab::Moondream,
        slug: "parakeet-ultra",
        file: "parakeet-ultra-Q8_0.gguf",
        bytes: 740_363_168,
        coverage: Coverage::Only(PARAKEET),
        sha256: "007a59761e9258779f189df396b50d12b83bb5b79e66df4b955c230d2f2a0a59",
    },
    Model {
        id: ModelId::WhisperLargeV3Turbo,
        name: "Whisper Large v3 Turbo",
        lab: Lab::OpenAi,
        slug: "whisper-large-v3-turbo",
        file: "whisper-large-v3-turbo-Q8_0.gguf",
        bytes: 886_381_728,
        coverage: Coverage::AllExcept(&[]),
        sha256: "257aa7ec9121c22c167d5e2c49e3e76b4ba0e6e27ebc13074eba0a80f8190220",
    },
];

#[cfg(target_arch = "wasm32")]
impl Model {
    #[must_use]
    pub fn browser_url(self) -> String {
        format!("https://cdn.artisan.st/download/{}", self.slug)
    }
}

#[must_use]
pub fn ranked(tongue: Option<Language>, eligible: impl Fn(&Model) -> bool) -> Vec<Model> {
    let mut models: Vec<_> = MODELS.into_iter().filter(eligible).collect();
    if let Some(language) = tongue {
        models.sort_by_key(|model| !model.coverage.supports(language));
    }
    models
}
