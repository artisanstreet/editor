use crate::Language;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Country([u8; 2]);

impl Country {
    #[must_use]
    pub fn from_alpha2(code: &str) -> Option<Self> {
        match code.trim().to_ascii_uppercase().as_bytes() {
            [b'X', b'X'] => None,
            &[first, second] if first.is_ascii_uppercase() && second.is_ascii_uppercase() => {
                Some(Self([first, second]))
            }
            _ => None,
        }
    }

    #[must_use]
    pub fn for_language(language: Language, location: Option<Self>) -> Self {
        if let Some(local) = location.filter(|country| {
            country
                .spoken()
                .iter()
                .any(|(spoken, _)| *spoken == language)
        }) {
            return local;
        }
        let code = match language {
            Language::Pashto => "AF",
            Language::Albanian => "AL",
            Language::Armenian => "AM",
            Language::Azerbaijani => "AZ",
            Language::Bosnian => "BA",
            Language::Bengali => "BD",
            Language::Bulgarian => "BG",
            Language::Belarusian => "BY",
            Language::Lingala => "CD",
            Language::Chinese => "CN",
            Language::Czech => "CZ",
            Language::German => "DE",
            Language::Danish => "DK",
            Language::Estonian => "EE",
            Language::Arabic => "EG",
            Language::Catalan | Language::Spanish | Language::Basque | Language::Galician => "ES",
            Language::Amharic => "ET",
            Language::Finnish => "FI",
            Language::Faroese => "FO",
            Language::Breton | Language::French | Language::Occitan => "FR",
            Language::Welsh | Language::English => "GB",
            Language::Georgian => "GE",
            Language::Greek => "GR",
            Language::Cantonese => "HK",
            Language::Croatian => "HR",
            Language::HaitianCreole => "HT",
            Language::Hungarian => "HU",
            Language::Indonesian | Language::Javanese | Language::Sundanese => "ID",
            Language::Hebrew => "IL",
            Language::Assamese
            | Language::Tibetan
            | Language::Gujarati
            | Language::Hindi
            | Language::Kannada
            | Language::Malayalam
            | Language::Marathi
            | Language::Punjabi
            | Language::Sanskrit
            | Language::Tamil
            | Language::Telugu => "IN",
            Language::Persian => "IR",
            Language::Icelandic => "IS",
            Language::Italian => "IT",
            Language::Japanese => "JP",
            Language::Swahili => "KE",
            Language::Khmer => "KH",
            Language::Korean => "KR",
            Language::Kazakh => "KZ",
            Language::Lao => "LA",
            Language::Sinhala => "LK",
            Language::Lithuanian => "LT",
            Language::Luxembourgish => "LU",
            Language::Latvian => "LV",
            Language::Malagasy => "MG",
            Language::Macedonian => "MK",
            Language::Burmese => "MM",
            Language::Mongolian => "MN",
            Language::Maltese => "MT",
            Language::Malay => "MY",
            Language::Hausa | Language::Yoruba => "NG",
            Language::Dutch => "NL",
            Language::Nynorsk | Language::Norwegian => "NO",
            Language::Nepali => "NP",
            Language::Maori => "NZ",
            Language::Tagalog => "PH",
            Language::Sindhi | Language::Urdu => "PK",
            Language::Polish => "PL",
            Language::Portuguese => "PT",
            Language::Romanian => "RO",
            Language::Serbian => "RS",
            Language::Bashkir | Language::Russian | Language::Tatar => "RU",
            Language::Swedish => "SE",
            Language::Slovenian => "SI",
            Language::Slovak => "SK",
            Language::Somali => "SO",
            Language::Thai => "TH",
            Language::Tajik => "TJ",
            Language::Turkmen => "TM",
            Language::Turkish => "TR",
            Language::Ukrainian => "UA",
            Language::Hawaiian | Language::Yiddish => "US",
            Language::Uzbek => "UZ",
            Language::Latin => "VA",
            Language::Vietnamese => "VN",
            Language::Afrikaans => "ZA",
            Language::Shona => "ZW",
        };
        Self::from_alpha2(code).expect("invariant: a speech language has a two-letter home country")
    }

    #[must_use]
    pub fn code(self) -> String {
        self.0.iter().map(|byte| char::from(*byte)).collect()
    }

    #[must_use]
    pub fn spoken(self) -> &'static [(Language, f64)] {
        SPOKEN
            .iter()
            .find(|(code, _)| code.as_bytes() == self.0)
            .map_or(&[], |(_, languages)| languages)
    }
}

const SPOKEN: &[(&str, &[(Language, f64)])] = &[
    (
        "AD",
        &[
            (Language::Catalan, 0.6),
            (Language::Spanish, 0.3),
            (Language::French, 0.1),
        ],
    ),
    (
        "AE",
        &[
            (Language::Arabic, 0.5),
            (Language::English, 0.3),
            (Language::Hindi, 0.1),
            (Language::Urdu, 0.1),
        ],
    ),
    ("AF", &[(Language::Persian, 0.5), (Language::Pashto, 0.5)]),
    ("AL", &[(Language::Albanian, 1.0)]),
    (
        "AM",
        &[(Language::Armenian, 0.95), (Language::Russian, 0.05)],
    ),
    ("AO", &[(Language::Portuguese, 1.0)]),
    ("AR", &[(Language::Spanish, 1.0)]),
    ("AT", &[(Language::German, 1.0)]),
    ("AU", &[(Language::English, 1.0)]),
    (
        "AZ",
        &[(Language::Azerbaijani, 0.9), (Language::Russian, 0.1)],
    ),
    (
        "BA",
        &[
            (Language::Bosnian, 0.5),
            (Language::Serbian, 0.3),
            (Language::Croatian, 0.2),
        ],
    ),
    ("BD", &[(Language::Bengali, 1.0)]),
    ("BE", &[(Language::Dutch, 0.6), (Language::French, 0.4)]),
    ("BG", &[(Language::Bulgarian, 1.0)]),
    ("BH", &[(Language::Arabic, 0.8), (Language::English, 0.2)]),
    ("BO", &[(Language::Spanish, 1.0)]),
    ("BR", &[(Language::Portuguese, 1.0)]),
    (
        "BY",
        &[(Language::Russian, 0.7), (Language::Belarusian, 0.3)],
    ),
    ("CA", &[(Language::English, 0.75), (Language::French, 0.25)]),
    ("CD", &[(Language::French, 0.6), (Language::Lingala, 0.4)]),
    (
        "CH",
        &[
            (Language::German, 0.65),
            (Language::French, 0.25),
            (Language::Italian, 0.1),
        ],
    ),
    ("CI", &[(Language::French, 1.0)]),
    ("CL", &[(Language::Spanish, 1.0)]),
    ("CM", &[(Language::French, 0.8), (Language::English, 0.2)]),
    ("CN", &[(Language::Chinese, 1.0)]),
    ("CO", &[(Language::Spanish, 1.0)]),
    ("CR", &[(Language::Spanish, 1.0)]),
    ("CU", &[(Language::Spanish, 1.0)]),
    ("CY", &[(Language::Greek, 0.8), (Language::Turkish, 0.2)]),
    ("CZ", &[(Language::Czech, 1.0)]),
    ("DE", &[(Language::German, 1.0)]),
    ("DK", &[(Language::Danish, 1.0)]),
    ("DO", &[(Language::Spanish, 1.0)]),
    ("DZ", &[(Language::Arabic, 0.8), (Language::French, 0.2)]),
    ("EC", &[(Language::Spanish, 1.0)]),
    ("EE", &[(Language::Estonian, 0.7), (Language::Russian, 0.3)]),
    ("EG", &[(Language::Arabic, 1.0)]),
    (
        "ES",
        &[
            (Language::Spanish, 0.8),
            (Language::Catalan, 0.15),
            (Language::Galician, 0.03),
            (Language::Basque, 0.02),
        ],
    ),
    ("ET", &[(Language::Amharic, 1.0)]),
    (
        "FI",
        &[(Language::Finnish, 0.95), (Language::Swedish, 0.05)],
    ),
    ("FO", &[(Language::Faroese, 1.0)]),
    ("FR", &[(Language::French, 1.0)]),
    ("GB", &[(Language::English, 0.98), (Language::Welsh, 0.02)]),
    ("GE", &[(Language::Georgian, 1.0)]),
    ("GH", &[(Language::English, 1.0)]),
    ("GR", &[(Language::Greek, 1.0)]),
    ("GT", &[(Language::Spanish, 1.0)]),
    (
        "HK",
        &[(Language::Cantonese, 0.9), (Language::English, 0.1)],
    ),
    ("HN", &[(Language::Spanish, 1.0)]),
    ("HR", &[(Language::Croatian, 1.0)]),
    (
        "HT",
        &[(Language::HaitianCreole, 0.8), (Language::French, 0.2)],
    ),
    ("HU", &[(Language::Hungarian, 1.0)]),
    (
        "ID",
        &[
            (Language::Indonesian, 0.85),
            (Language::Javanese, 0.1),
            (Language::Sundanese, 0.05),
        ],
    ),
    ("IE", &[(Language::English, 1.0)]),
    (
        "IL",
        &[
            (Language::Hebrew, 0.8),
            (Language::Arabic, 0.15),
            (Language::Russian, 0.05),
        ],
    ),
    (
        "IN",
        &[
            (Language::Hindi, 0.45),
            (Language::English, 0.15),
            (Language::Bengali, 0.08),
            (Language::Marathi, 0.07),
            (Language::Telugu, 0.07),
            (Language::Tamil, 0.06),
            (Language::Gujarati, 0.04),
            (Language::Kannada, 0.04),
            (Language::Malayalam, 0.03),
            (Language::Punjabi, 0.01),
        ],
    ),
    ("IQ", &[(Language::Arabic, 1.0)]),
    ("IR", &[(Language::Persian, 1.0)]),
    ("IS", &[(Language::Icelandic, 1.0)]),
    ("IT", &[(Language::Italian, 1.0)]),
    ("JM", &[(Language::English, 1.0)]),
    ("JO", &[(Language::Arabic, 1.0)]),
    ("JP", &[(Language::Japanese, 1.0)]),
    ("KE", &[(Language::Swahili, 0.6), (Language::English, 0.4)]),
    ("KG", &[(Language::Russian, 1.0)]),
    ("KH", &[(Language::Khmer, 1.0)]),
    ("KR", &[(Language::Korean, 1.0)]),
    ("KW", &[(Language::Arabic, 1.0)]),
    ("KZ", &[(Language::Kazakh, 0.5), (Language::Russian, 0.5)]),
    ("LA", &[(Language::Lao, 1.0)]),
    ("LB", &[(Language::Arabic, 0.8), (Language::French, 0.2)]),
    ("LK", &[(Language::Sinhala, 0.75), (Language::Tamil, 0.25)]),
    ("LT", &[(Language::Lithuanian, 1.0)]),
    (
        "LU",
        &[
            (Language::Luxembourgish, 0.5),
            (Language::French, 0.3),
            (Language::German, 0.2),
        ],
    ),
    (
        "LV",
        &[(Language::Latvian, 0.65), (Language::Russian, 0.35)],
    ),
    ("MA", &[(Language::Arabic, 0.8), (Language::French, 0.2)]),
    ("MD", &[(Language::Romanian, 0.8), (Language::Russian, 0.2)]),
    ("ME", &[(Language::Serbian, 1.0)]),
    ("MG", &[(Language::Malagasy, 0.8), (Language::French, 0.2)]),
    (
        "MK",
        &[(Language::Macedonian, 0.75), (Language::Albanian, 0.25)],
    ),
    ("MM", &[(Language::Burmese, 1.0)]),
    ("MN", &[(Language::Mongolian, 1.0)]),
    ("MO", &[(Language::Cantonese, 1.0)]),
    ("MT", &[(Language::Maltese, 0.7), (Language::English, 0.3)]),
    ("MX", &[(Language::Spanish, 1.0)]),
    (
        "MY",
        &[
            (Language::Malay, 0.6),
            (Language::English, 0.2),
            (Language::Chinese, 0.2),
        ],
    ),
    (
        "NG",
        &[
            (Language::English, 0.5),
            (Language::Hausa, 0.3),
            (Language::Yoruba, 0.2),
        ],
    ),
    ("NI", &[(Language::Spanish, 1.0)]),
    ("NL", &[(Language::Dutch, 1.0)]),
    ("NO", &[(Language::Norwegian, 1.0)]),
    ("NP", &[(Language::Nepali, 1.0)]),
    ("NZ", &[(Language::English, 0.97), (Language::Maori, 0.03)]),
    ("OM", &[(Language::Arabic, 1.0)]),
    ("PA", &[(Language::Spanish, 1.0)]),
    ("PE", &[(Language::Spanish, 1.0)]),
    ("PH", &[(Language::Tagalog, 0.6), (Language::English, 0.4)]),
    (
        "PK",
        &[
            (Language::Urdu, 0.6),
            (Language::Punjabi, 0.2),
            (Language::Pashto, 0.1),
            (Language::Sindhi, 0.1),
        ],
    ),
    ("PL", &[(Language::Polish, 1.0)]),
    ("PR", &[(Language::Spanish, 0.9), (Language::English, 0.1)]),
    ("PT", &[(Language::Portuguese, 1.0)]),
    ("PY", &[(Language::Spanish, 1.0)]),
    ("QA", &[(Language::Arabic, 0.7), (Language::English, 0.3)]),
    ("RO", &[(Language::Romanian, 1.0)]),
    ("RS", &[(Language::Serbian, 1.0)]),
    (
        "RU",
        &[
            (Language::Russian, 0.95),
            (Language::Tatar, 0.03),
            (Language::Bashkir, 0.02),
        ],
    ),
    ("SA", &[(Language::Arabic, 1.0)]),
    ("SE", &[(Language::Swedish, 1.0)]),
    (
        "SG",
        &[
            (Language::English, 0.5),
            (Language::Chinese, 0.35),
            (Language::Malay, 0.1),
            (Language::Tamil, 0.05),
        ],
    ),
    ("SI", &[(Language::Slovenian, 1.0)]),
    ("SK", &[(Language::Slovak, 0.9), (Language::Hungarian, 0.1)]),
    ("SN", &[(Language::French, 1.0)]),
    ("SO", &[(Language::Somali, 1.0)]),
    ("SV", &[(Language::Spanish, 1.0)]),
    ("SY", &[(Language::Arabic, 1.0)]),
    ("TH", &[(Language::Thai, 1.0)]),
    ("TJ", &[(Language::Tajik, 0.9), (Language::Russian, 0.1)]),
    ("TM", &[(Language::Turkmen, 0.9), (Language::Russian, 0.1)]),
    ("TN", &[(Language::Arabic, 0.8), (Language::French, 0.2)]),
    ("TR", &[(Language::Turkish, 1.0)]),
    ("TW", &[(Language::Chinese, 1.0)]),
    ("TZ", &[(Language::Swahili, 0.9), (Language::English, 0.1)]),
    (
        "UA",
        &[(Language::Ukrainian, 0.7), (Language::Russian, 0.3)],
    ),
    ("UG", &[(Language::English, 0.6), (Language::Swahili, 0.4)]),
    (
        "US",
        &[(Language::English, 0.88), (Language::Spanish, 0.12)],
    ),
    ("UY", &[(Language::Spanish, 1.0)]),
    ("UZ", &[(Language::Uzbek, 0.85), (Language::Russian, 0.15)]),
    ("VE", &[(Language::Spanish, 1.0)]),
    ("VN", &[(Language::Vietnamese, 1.0)]),
    ("YE", &[(Language::Arabic, 1.0)]),
    (
        "ZA",
        &[(Language::English, 0.5), (Language::Afrikaans, 0.5)],
    ),
    ("ZW", &[(Language::English, 0.5), (Language::Shona, 0.5)]),
];
