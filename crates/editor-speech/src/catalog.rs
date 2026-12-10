use crate::Language;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lab {
    Nvidia,
    OpenAi,
}

impl Lab {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA",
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
    ParakeetUnifiedEnglish,
    ParakeetTdtV3,
    WhisperLargeV3Turbo,
    WhisperSmall,
    ParakeetTdtCtc110m,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Model {
    pub id: ModelId,
    pub name: &'static str,
    pub lab: Lab,
    pub repository: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub coverage: Coverage,
    pub english_error_percent: f32,
}

const PARAKEET_V3: &[Language] = &[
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

pub const MODELS: [Model; 5] = [
    Model {
        id: ModelId::ParakeetUnifiedEnglish,
        name: "Parakeet Unified English 0.6B",
        lab: Lab::Nvidia,
        repository: "handy-computer/parakeet-unified-en-0.6b-gguf",
        file: "parakeet-unified-en-0.6b-Q8_0.gguf",
        bytes: 731_357_568,
        coverage: Coverage::Only(&[Language::English]),
        english_error_percent: 3.99,
    },
    Model {
        id: ModelId::ParakeetTdtV3,
        name: "Parakeet TDT 0.6B v3",
        lab: Lab::Nvidia,
        repository: "handy-computer/parakeet-tdt-0.6b-v3-gguf",
        file: "parakeet-tdt-0.6b-v3-Q8_0.gguf",
        bytes: 739_508_576,
        coverage: Coverage::Only(PARAKEET_V3),
        english_error_percent: 4.83,
    },
    Model {
        id: ModelId::WhisperLargeV3Turbo,
        name: "Whisper Large v3 Turbo",
        lab: Lab::OpenAi,
        repository: "handy-computer/whisper-large-v3-turbo-gguf",
        file: "whisper-large-v3-turbo-Q8_0.gguf",
        bytes: 886_381_760,
        coverage: Coverage::AllExcept(&[]),
        english_error_percent: 4.38,
    },
    Model {
        id: ModelId::WhisperSmall,
        name: "Whisper Small",
        lab: Lab::OpenAi,
        repository: "handy-computer/whisper-small-gguf",
        file: "whisper-small-Q8_0.gguf",
        bytes: 269_751_136,
        coverage: Coverage::AllExcept(&[Language::Cantonese]),
        english_error_percent: 6.51,
    },
    Model {
        id: ModelId::ParakeetTdtCtc110m,
        name: "Parakeet TDT-CTC 110M",
        lab: Lab::Nvidia,
        repository: "handy-computer/parakeet-tdt_ctc-110m-gguf",
        file: "parakeet-tdt_ctc-110m-Q8_0.gguf",
        bytes: 135_373_280,
        coverage: Coverage::Only(&[Language::English]),
        english_error_percent: 6.11,
    },
];

#[must_use]
pub fn recommended(tongue: Language) -> ModelId {
    MODELS
        .iter()
        .find(|model| model.coverage.supports(tongue))
        .map(|model| model.id)
        .expect("invariant: Whisper Large v3 Turbo covers every language")
}
