use super::SettingsController;
use aqua_core::ImageRef;
use editor_speech::Country;

macro_rules! flags {
    ($($code:literal),+ $(,)?) => {
        fn artwork(code:&str) -> &'static [u8] {
            match code {
                $($code => include_bytes!(concat!("flags/", $code, ".png")),)+
                _ => unreachable!("invariant: missing speech flag for {code}"),
            }
        }
    }
}

flags!(
    "ad", "ae", "af", "al", "am", "ao", "ar", "at", "au", "az", "ba", "bd", "be", "bg", "bh", "bo",
    "br", "by", "ca", "cd", "ch", "ci", "cl", "cm", "cn", "co", "cr", "cu", "cy", "cz", "de", "dk",
    "do", "dz", "ec", "ee", "eg", "es", "et", "fi", "fo", "fr", "gb", "ge", "gh", "gr", "gt", "hk",
    "hn", "hr", "ht", "hu", "id", "ie", "il", "in", "iq", "ir", "is", "it", "jm", "jo", "jp", "ke",
    "kg", "kh", "kr", "kw", "kz", "la", "lb", "lk", "lt", "lu", "lv", "ma", "md", "me", "mg", "mk",
    "mm", "mn", "mo", "mt", "mx", "my", "ng", "ni", "nl", "no", "np", "nz", "om", "pa", "pe", "ph",
    "pk", "pl", "pr", "pt", "py", "qa", "ro", "rs", "ru", "sa", "se", "sg", "si", "sk", "sn", "so",
    "sv", "sy", "th", "tj", "tm", "tn", "tr", "tw", "tz", "ua", "ug", "us", "uy", "uz", "va", "ve",
    "vn", "ye", "za", "zw"
);

pub(super) struct Banner {
    country: Country,
    pub(super) field: ImageRef,
    pub(super) aspect: f32,
}

fn upload(
    assets: &aqua::images::ImageAssets,
    pixels: image::RgbaImage,
) -> Result<ImageRef, aqua::images::ImageAssetError> {
    let decoded =
        aqua::images::DecodedImage::from_rgba(pixels.width(), pixels.height(), pixels.into_raw())
            .expect("invariant: flag pixels match their image dimensions");
    assets.insert(decoded).map(Into::into)
}

impl Banner {
    fn load(
        country: Country,
        assets: &aqua::images::ImageAssets,
    ) -> Result<Self, aqua::images::ImageAssetError> {
        let source = image::load_from_memory_with_format(
            artwork(&country.code().to_ascii_lowercase()),
            image::ImageFormat::Png,
        )
        .expect("invariant: bundled speech flags are PNG images")
        .into_rgba8();
        let field = image::imageops::crop_imm(&source, 1, 0, source.width() - 1, source.height())
            .to_image();
        let dimension = |pixels| {
            f32::from(u16::try_from(pixels).expect("invariant: speech flag dimensions fit u16"))
        };
        Ok(Self {
            country,
            field: upload(assets, field)?,
            aspect: dimension(source.width() - 1) / dimension(source.height()),
        })
    }
}

impl SettingsController {
    pub fn prepare_speech_flag(
        &mut self,
        core: &editor_core::Core,
        assets: &aqua::images::ImageAssets,
    ) {
        if !matches!(
            core.screen(),
            editor_core::Screen::Settings(editor_core::SettingsPage::Speech)
        ) {
            return;
        }
        self.prepare_voice_language(core, assets);
    }

    pub fn prepare_voice_language(
        &mut self,
        core: &editor_core::Core,
        assets: &aqua::images::ImageAssets,
    ) {
        let Some(language) = self.speech.language(core) else {
            self.speech.banner = None;
            return;
        };
        let location = core
            .account()
            .profile()
            .and_then(|profile| profile.country.as_ref())
            .and_then(|code| Country::from_alpha2(code.as_str()));
        let country = Country::for_language(language, location);
        if self
            .speech
            .banner
            .as_ref()
            .is_some_and(|banner| banner.country == country)
        {
            return;
        }
        self.speech.banner = match Banner::load(country, assets) {
            Ok(banner) => Some(banner),
            Err(error) => {
                tracing::warn!(?country, ?error, "Could not display speech flag");
                None
            }
        };
    }
}
