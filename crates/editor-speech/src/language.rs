use icu_locale_core::{LanguageIdentifier, Locale};

macro_rules! languages {
    ($($variant:ident => $code:literal, $name:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Language {
            $($variant,)*
        }

        impl Language {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            #[must_use]
            pub const fn code(self) -> &'static str {
                match self {
                    $(Self::$variant => $code,)*
                }
            }

            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }

            fn from_canonical(code: &str) -> Option<Self> {
                match code {
                    $($code => Some(Self::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

languages! {
    Afrikaans => "af", "Afrikaans";
    Amharic => "am", "Amharic";
    Arabic => "ar", "Arabic";
    Assamese => "as", "Assamese";
    Azerbaijani => "az", "Azerbaijani";
    Bashkir => "ba", "Bashkir";
    Belarusian => "be", "Belarusian";
    Bulgarian => "bg", "Bulgarian";
    Bengali => "bn", "Bengali";
    Tibetan => "bo", "Tibetan";
    Breton => "br", "Breton";
    Bosnian => "bs", "Bosnian";
    Catalan => "ca", "Catalan";
    Czech => "cs", "Czech";
    Welsh => "cy", "Welsh";
    Danish => "da", "Danish";
    German => "de", "German";
    Greek => "el", "Greek";
    English => "en", "English";
    Spanish => "es", "Spanish";
    Estonian => "et", "Estonian";
    Basque => "eu", "Basque";
    Persian => "fa", "Persian";
    Finnish => "fi", "Finnish";
    Faroese => "fo", "Faroese";
    French => "fr", "French";
    Galician => "gl", "Galician";
    Gujarati => "gu", "Gujarati";
    Hawaiian => "haw", "Hawaiian";
    Hausa => "ha", "Hausa";
    Hebrew => "he", "Hebrew";
    Hindi => "hi", "Hindi";
    Croatian => "hr", "Croatian";
    HaitianCreole => "ht", "Haitian Creole";
    Hungarian => "hu", "Hungarian";
    Armenian => "hy", "Armenian";
    Indonesian => "id", "Indonesian";
    Icelandic => "is", "Icelandic";
    Italian => "it", "Italian";
    Japanese => "ja", "Japanese";
    Javanese => "jw", "Javanese";
    Georgian => "ka", "Georgian";
    Kazakh => "kk", "Kazakh";
    Khmer => "km", "Khmer";
    Kannada => "kn", "Kannada";
    Korean => "ko", "Korean";
    Latin => "la", "Latin";
    Luxembourgish => "lb", "Luxembourgish";
    Lingala => "ln", "Lingala";
    Lao => "lo", "Lao";
    Lithuanian => "lt", "Lithuanian";
    Latvian => "lv", "Latvian";
    Malagasy => "mg", "Malagasy";
    Maori => "mi", "Māori";
    Macedonian => "mk", "Macedonian";
    Malayalam => "ml", "Malayalam";
    Mongolian => "mn", "Mongolian";
    Marathi => "mr", "Marathi";
    Malay => "ms", "Malay";
    Maltese => "mt", "Maltese";
    Burmese => "my", "Burmese";
    Nepali => "ne", "Nepali";
    Dutch => "nl", "Dutch";
    Nynorsk => "nn", "Nynorsk";
    Norwegian => "no", "Norwegian";
    Occitan => "oc", "Occitan";
    Punjabi => "pa", "Punjabi";
    Polish => "pl", "Polish";
    Pashto => "ps", "Pashto";
    Portuguese => "pt", "Portuguese";
    Romanian => "ro", "Romanian";
    Russian => "ru", "Russian";
    Sanskrit => "sa", "Sanskrit";
    Sindhi => "sd", "Sindhi";
    Sinhala => "si", "Sinhala";
    Slovak => "sk", "Slovak";
    Slovenian => "sl", "Slovenian";
    Shona => "sn", "Shona";
    Somali => "so", "Somali";
    Albanian => "sq", "Albanian";
    Serbian => "sr", "Serbian";
    Sundanese => "su", "Sundanese";
    Swedish => "sv", "Swedish";
    Swahili => "sw", "Swahili";
    Tamil => "ta", "Tamil";
    Telugu => "te", "Telugu";
    Tajik => "tg", "Tajik";
    Thai => "th", "Thai";
    Turkmen => "tk", "Turkmen";
    Tagalog => "tl", "Tagalog";
    Turkish => "tr", "Turkish";
    Tatar => "tt", "Tatar";
    Ukrainian => "uk", "Ukrainian";
    Urdu => "ur", "Urdu";
    Uzbek => "uz", "Uzbek";
    Vietnamese => "vi", "Vietnamese";
    Yiddish => "yi", "Yiddish";
    Yoruba => "yo", "Yoruba";
    Cantonese => "yue", "Cantonese";
    Chinese => "zh", "Chinese";
}

impl Language {
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        let code = code.to_ascii_lowercase();
        match code.as_str() {
            "nb" | "nob" | "nor" => Some(Self::Norwegian),
            "nno" => Some(Self::Nynorsk),
            "iw" => Some(Self::Hebrew),
            "in" => Some(Self::Indonesian),
            "jv" => Some(Self::Javanese),
            "fil" => Some(Self::Tagalog),
            "ji" => Some(Self::Yiddish),
            "mo" => Some(Self::Romanian),
            "sh" => Some(Self::Serbian),
            "cmn" => Some(Self::Chinese),
            "eng" => Some(Self::English),
            code => Self::from_canonical(code),
        }
    }

    #[must_use]
    pub fn from_tag(tag: &str) -> Option<Self> {
        let tag = tag
            .split(['.', '@'])
            .next()
            .expect("invariant: split yields at least one piece")
            .replace('_', "-");
        match tag.as_str() {
            "" | "C" | "POSIX" => None,
            tag => match Locale::try_from_str(tag) {
                Ok(locale) => Self::from_identifier(&locale.id),
                Err(_unparsable_tag) => tag.split('-').next().and_then(Self::from_code),
            },
        }
    }

    fn from_identifier(identifier: &LanguageIdentifier) -> Option<Self> {
        let chinese_region = identifier
            .region
            .is_some_and(|region| matches!(region.as_str(), "HK" | "MO"));
        match identifier.language.as_str() {
            "zh" if chinese_region => Some(Self::Cantonese),
            code => Self::from_code(code),
        }
    }

    #[must_use]
    pub(crate) const fn from_whatlang(lang: whatlang::Lang) -> Option<Self> {
        use whatlang::Lang;
        match lang {
            Lang::Eng => Some(Self::English),
            Lang::Rus => Some(Self::Russian),
            Lang::Cmn => Some(Self::Chinese),
            Lang::Spa => Some(Self::Spanish),
            Lang::Por => Some(Self::Portuguese),
            Lang::Ita => Some(Self::Italian),
            Lang::Ben => Some(Self::Bengali),
            Lang::Fra => Some(Self::French),
            Lang::Deu => Some(Self::German),
            Lang::Ukr => Some(Self::Ukrainian),
            Lang::Kat => Some(Self::Georgian),
            Lang::Ara => Some(Self::Arabic),
            Lang::Hin => Some(Self::Hindi),
            Lang::Jpn => Some(Self::Japanese),
            Lang::Heb => Some(Self::Hebrew),
            Lang::Yid => Some(Self::Yiddish),
            Lang::Pol => Some(Self::Polish),
            Lang::Amh => Some(Self::Amharic),
            Lang::Jav => Some(Self::Javanese),
            Lang::Kor => Some(Self::Korean),
            Lang::Nob => Some(Self::Norwegian),
            Lang::Dan => Some(Self::Danish),
            Lang::Swe => Some(Self::Swedish),
            Lang::Fin => Some(Self::Finnish),
            Lang::Tur => Some(Self::Turkish),
            Lang::Nld => Some(Self::Dutch),
            Lang::Hun => Some(Self::Hungarian),
            Lang::Ces => Some(Self::Czech),
            Lang::Ell => Some(Self::Greek),
            Lang::Bul => Some(Self::Bulgarian),
            Lang::Bel => Some(Self::Belarusian),
            Lang::Mar => Some(Self::Marathi),
            Lang::Kan => Some(Self::Kannada),
            Lang::Ron => Some(Self::Romanian),
            Lang::Slv => Some(Self::Slovenian),
            Lang::Hrv => Some(Self::Croatian),
            Lang::Srp => Some(Self::Serbian),
            Lang::Mkd => Some(Self::Macedonian),
            Lang::Lit => Some(Self::Lithuanian),
            Lang::Lav => Some(Self::Latvian),
            Lang::Est => Some(Self::Estonian),
            Lang::Tam => Some(Self::Tamil),
            Lang::Vie => Some(Self::Vietnamese),
            Lang::Urd => Some(Self::Urdu),
            Lang::Tha => Some(Self::Thai),
            Lang::Guj => Some(Self::Gujarati),
            Lang::Uzb => Some(Self::Uzbek),
            Lang::Pan => Some(Self::Punjabi),
            Lang::Aze => Some(Self::Azerbaijani),
            Lang::Ind => Some(Self::Indonesian),
            Lang::Tel => Some(Self::Telugu),
            Lang::Pes => Some(Self::Persian),
            Lang::Mal => Some(Self::Malayalam),
            Lang::Mya => Some(Self::Burmese),
            Lang::Nep => Some(Self::Nepali),
            Lang::Sin => Some(Self::Sinhala),
            Lang::Khm => Some(Self::Khmer),
            Lang::Tuk => Some(Self::Turkmen),
            Lang::Sna => Some(Self::Shona),
            Lang::Afr => Some(Self::Afrikaans),
            Lang::Lat => Some(Self::Latin),
            Lang::Slk => Some(Self::Slovak),
            Lang::Cat => Some(Self::Catalan),
            Lang::Tgl => Some(Self::Tagalog),
            Lang::Hye => Some(Self::Armenian),
            Lang::Cym => Some(Self::Welsh),
            Lang::Epo | Lang::Ori | Lang::Aka | Lang::Zul => None,
        }
    }

    #[must_use]
    pub(crate) const fn to_whatlang(self) -> Option<whatlang::Lang> {
        use whatlang::Lang;
        match self {
            Self::English => Some(Lang::Eng),
            Self::Russian => Some(Lang::Rus),
            Self::Chinese | Self::Cantonese => Some(Lang::Cmn),
            Self::Spanish => Some(Lang::Spa),
            Self::Portuguese => Some(Lang::Por),
            Self::Italian => Some(Lang::Ita),
            Self::Bengali => Some(Lang::Ben),
            Self::French => Some(Lang::Fra),
            Self::German => Some(Lang::Deu),
            Self::Ukrainian => Some(Lang::Ukr),
            Self::Georgian => Some(Lang::Kat),
            Self::Arabic => Some(Lang::Ara),
            Self::Hindi => Some(Lang::Hin),
            Self::Japanese => Some(Lang::Jpn),
            Self::Hebrew => Some(Lang::Heb),
            Self::Yiddish => Some(Lang::Yid),
            Self::Polish => Some(Lang::Pol),
            Self::Amharic => Some(Lang::Amh),
            Self::Javanese => Some(Lang::Jav),
            Self::Korean => Some(Lang::Kor),
            Self::Norwegian | Self::Nynorsk => Some(Lang::Nob),
            Self::Danish => Some(Lang::Dan),
            Self::Swedish => Some(Lang::Swe),
            Self::Finnish => Some(Lang::Fin),
            Self::Turkish => Some(Lang::Tur),
            Self::Dutch => Some(Lang::Nld),
            Self::Hungarian => Some(Lang::Hun),
            Self::Czech => Some(Lang::Ces),
            Self::Greek => Some(Lang::Ell),
            Self::Bulgarian => Some(Lang::Bul),
            Self::Belarusian => Some(Lang::Bel),
            Self::Marathi => Some(Lang::Mar),
            Self::Kannada => Some(Lang::Kan),
            Self::Romanian => Some(Lang::Ron),
            Self::Slovenian => Some(Lang::Slv),
            Self::Croatian | Self::Bosnian => Some(Lang::Hrv),
            Self::Serbian => Some(Lang::Srp),
            Self::Macedonian => Some(Lang::Mkd),
            Self::Lithuanian => Some(Lang::Lit),
            Self::Latvian => Some(Lang::Lav),
            Self::Estonian => Some(Lang::Est),
            Self::Tamil => Some(Lang::Tam),
            Self::Vietnamese => Some(Lang::Vie),
            Self::Urdu => Some(Lang::Urd),
            Self::Thai => Some(Lang::Tha),
            Self::Gujarati => Some(Lang::Guj),
            Self::Uzbek => Some(Lang::Uzb),
            Self::Punjabi => Some(Lang::Pan),
            Self::Azerbaijani => Some(Lang::Aze),
            Self::Indonesian | Self::Malay => Some(Lang::Ind),
            Self::Telugu => Some(Lang::Tel),
            Self::Persian | Self::Tajik => Some(Lang::Pes),
            Self::Malayalam => Some(Lang::Mal),
            Self::Burmese => Some(Lang::Mya),
            Self::Nepali => Some(Lang::Nep),
            Self::Sinhala => Some(Lang::Sin),
            Self::Khmer => Some(Lang::Khm),
            Self::Turkmen => Some(Lang::Tuk),
            Self::Shona => Some(Lang::Sna),
            Self::Afrikaans => Some(Lang::Afr),
            Self::Latin => Some(Lang::Lat),
            Self::Slovak => Some(Lang::Slk),
            Self::Catalan => Some(Lang::Cat),
            Self::Tagalog => Some(Lang::Tgl),
            Self::Armenian => Some(Lang::Hye),
            Self::Welsh => Some(Lang::Cym),
            Self::Assamese
            | Self::Bashkir
            | Self::Tibetan
            | Self::Breton
            | Self::Basque
            | Self::Faroese
            | Self::Galician
            | Self::Hawaiian
            | Self::Hausa
            | Self::HaitianCreole
            | Self::Icelandic
            | Self::Kazakh
            | Self::Luxembourgish
            | Self::Lingala
            | Self::Lao
            | Self::Malagasy
            | Self::Maori
            | Self::Mongolian
            | Self::Maltese
            | Self::Occitan
            | Self::Pashto
            | Self::Sanskrit
            | Self::Sindhi
            | Self::Somali
            | Self::Albanian
            | Self::Sundanese
            | Self::Swahili
            | Self::Tatar
            | Self::Yoruba => None,
        }
    }
}
