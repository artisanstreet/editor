use crate::Language;

#[must_use]
pub fn from_windows_layout(klid: &str) -> Option<Language> {
    let id = match u32::from_str_radix(klid.trim(), 16) {
        Ok(id) => id,
        Err(error) => {
            tracing::warn!(klid, %error, "parse a Windows keyboard layout id");
            return None;
        }
    };
    let langid = id & 0xFFFF;
    windows_language(langid & 0x3FF, langid >> 10)
}

const fn windows_language(primary: u32, sublanguage: u32) -> Option<Language> {
    let language = match (primary, sublanguage) {
        (0x01, _) => Language::Arabic,
        (0x02, _) => Language::Bulgarian,
        (0x03, _) => Language::Catalan,
        (0x04, _) => Language::Chinese,
        (0x05, _) => Language::Czech,
        (0x06, _) => Language::Danish,
        (0x07, _) => Language::German,
        (0x08, _) => Language::Greek,
        (0x09, _) => Language::English,
        (0x0A, _) => Language::Spanish,
        (0x0B, _) => Language::Finnish,
        (0x0C, _) => Language::French,
        (0x0D, _) => Language::Hebrew,
        (0x0E, _) => Language::Hungarian,
        (0x0F, _) => Language::Icelandic,
        (0x10, _) => Language::Italian,
        (0x11, _) => Language::Japanese,
        (0x12, _) => Language::Korean,
        (0x13, _) => Language::Dutch,
        (0x14, 0x02) => Language::Nynorsk,
        (0x14, _) => Language::Norwegian,
        (0x15, _) => Language::Polish,
        (0x16, _) => Language::Portuguese,
        (0x18, _) => Language::Romanian,
        (0x19, _) => Language::Russian,
        (0x1A, 0x01) => Language::Croatian,
        (0x1A, 0x05) => Language::Bosnian,
        (0x1A, _) => Language::Serbian,
        (0x1B, _) => Language::Slovak,
        (0x1C, _) => Language::Albanian,
        (0x1D, _) => Language::Swedish,
        (0x1E, _) => Language::Thai,
        (0x1F, _) => Language::Turkish,
        (0x20, _) => Language::Urdu,
        (0x21, _) => Language::Indonesian,
        (0x22, _) => Language::Ukrainian,
        (0x23, _) => Language::Belarusian,
        (0x24, _) => Language::Slovenian,
        (0x25, _) => Language::Estonian,
        (0x26, _) => Language::Latvian,
        (0x27, _) => Language::Lithuanian,
        (0x28, _) => Language::Tajik,
        (0x29, _) => Language::Persian,
        (0x2A, _) => Language::Vietnamese,
        (0x2B, _) => Language::Armenian,
        (0x2C, _) => Language::Azerbaijani,
        (0x2D, _) => Language::Basque,
        (0x2F, _) => Language::Macedonian,
        (0x36, _) => Language::Afrikaans,
        (0x37, _) => Language::Georgian,
        (0x38, _) => Language::Faroese,
        (0x39, _) => Language::Hindi,
        (0x3A, _) => Language::Maltese,
        (0x3E, _) => Language::Malay,
        (0x3F, _) => Language::Kazakh,
        (0x41, _) => Language::Swahili,
        (0x42, _) => Language::Turkmen,
        (0x43, _) => Language::Uzbek,
        (0x44, _) => Language::Tatar,
        (0x45, _) => Language::Bengali,
        (0x46, _) => Language::Punjabi,
        (0x47, _) => Language::Gujarati,
        (0x49, _) => Language::Tamil,
        (0x4A, _) => Language::Telugu,
        (0x4B, _) => Language::Kannada,
        (0x4C, _) => Language::Malayalam,
        (0x4D, _) => Language::Assamese,
        (0x4E, _) => Language::Marathi,
        (0x4F, _) => Language::Sanskrit,
        (0x50, _) => Language::Mongolian,
        (0x51, _) => Language::Tibetan,
        (0x52, _) => Language::Welsh,
        (0x53, _) => Language::Khmer,
        (0x54, _) => Language::Lao,
        (0x55, _) => Language::Burmese,
        (0x56, _) => Language::Galician,
        (0x5B, _) => Language::Sinhala,
        (0x5E, _) => Language::Amharic,
        (0x61, _) => Language::Nepali,
        (0x63, _) => Language::Pashto,
        (0x64, _) => Language::Tagalog,
        (0x68, _) => Language::Hausa,
        (0x6A, _) => Language::Yoruba,
        (0x6D, _) => Language::Bashkir,
        (0x6E, _) => Language::Luxembourgish,
        (0x7E, _) => Language::Breton,
        (0x81, _) => Language::Maori,
        (0x82, _) => Language::Occitan,
        _ => return None,
    };
    Some(language)
}

#[must_use]
pub fn from_xkb_layout(layout: &str) -> Option<Language> {
    let layout = layout
        .split(['(', ':'])
        .next()
        .expect("invariant: split yields at least one piece")
        .trim()
        .to_ascii_lowercase();
    let language = match layout.as_str() {
        "us" | "gb" | "au" | "ie" | "nz" | "za" => Language::English,
        "no" => Language::Norwegian,
        "se" => Language::Swedish,
        "dk" => Language::Danish,
        "fi" => Language::Finnish,
        "is" => Language::Icelandic,
        "fo" => Language::Faroese,
        "de" | "at" | "ch" => Language::German,
        "fr" | "be" | "ca" => Language::French,
        "es" | "latam" => Language::Spanish,
        "pt" | "br" => Language::Portuguese,
        "it" => Language::Italian,
        "nl" => Language::Dutch,
        "pl" => Language::Polish,
        "cz" => Language::Czech,
        "sk" => Language::Slovak,
        "hu" => Language::Hungarian,
        "ro" | "md" => Language::Romanian,
        "bg" => Language::Bulgarian,
        "gr" => Language::Greek,
        "tr" => Language::Turkish,
        "ru" => Language::Russian,
        "ua" => Language::Ukrainian,
        "by" => Language::Belarusian,
        "ee" => Language::Estonian,
        "lv" => Language::Latvian,
        "lt" => Language::Lithuanian,
        "si" => Language::Slovenian,
        "hr" => Language::Croatian,
        "rs" | "me" => Language::Serbian,
        "ba" => Language::Bosnian,
        "mk" => Language::Macedonian,
        "al" => Language::Albanian,
        "mt" => Language::Maltese,
        "il" => Language::Hebrew,
        "ara" | "eg" | "iq" | "sy" | "ma" | "dz" => Language::Arabic,
        "ir" => Language::Persian,
        "af" => Language::Pashto,
        "pk" => Language::Urdu,
        "in" => Language::Hindi,
        "bd" => Language::Bengali,
        "lk" => Language::Sinhala,
        "np" => Language::Nepali,
        "th" => Language::Thai,
        "vn" => Language::Vietnamese,
        "la" => Language::Lao,
        "kh" => Language::Khmer,
        "mm" => Language::Burmese,
        "jp" => Language::Japanese,
        "kr" => Language::Korean,
        "cn" | "tw" => Language::Chinese,
        "mn" => Language::Mongolian,
        "kz" => Language::Kazakh,
        "uz" => Language::Uzbek,
        "tj" => Language::Tajik,
        "tm" => Language::Turkmen,
        "az" => Language::Azerbaijani,
        "ge" => Language::Georgian,
        "am" => Language::Armenian,
        "et" => Language::Amharic,
        "ke" | "tz" => Language::Swahili,
        "ph" => Language::Tagalog,
        "id" => Language::Indonesian,
        "my" => Language::Malay,
        _ => return None,
    };
    Some(language)
}

fn assigned<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| value.trim().trim_matches('"'))
    })
}

fn split_layouts(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|layout| !layout.is_empty())
}

#[must_use]
pub fn layouts_from_default_keyboard(text: &str) -> Vec<&str> {
    assigned(text, "XKBLAYOUT").map_or_else(Vec::new, |value| split_layouts(value).collect())
}

#[must_use]
pub fn layouts_from_kxkbrc(text: &str) -> Vec<&str> {
    assigned(text, "LayoutList").map_or_else(Vec::new, |value| split_layouts(value).collect())
}

#[must_use]
pub fn layouts_from_xorg(text: &str) -> Vec<&str> {
    text.lines()
        .find_map(|line| {
            let mut quoted = line.split('"').skip(1).step_by(2);
            match (quoted.next(), quoted.next()) {
                (Some("XkbLayout"), Some(value)) => Some(value),
                _ => None,
            }
        })
        .map_or_else(Vec::new, |value| split_layouts(value).collect())
}
