use editor_speech::{Language, ModelId, recommended};

#[test]
fn recommendation_prefers_the_fastest_model_that_covers_the_tongue() {
    assert_eq!(
        recommended(Language::English),
        ModelId::ParakeetUnifiedEnglish
    );
    assert_eq!(recommended(Language::German), ModelId::ParakeetTdtV3);
    assert_eq!(
        recommended(Language::Norwegian),
        ModelId::WhisperLargeV3Turbo
    );
    assert_eq!(
        recommended(Language::Cantonese),
        ModelId::WhisperLargeV3Turbo
    );
}
