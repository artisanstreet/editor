use editor_speech::{Language, ModelId, ranked};

#[test]
fn stable_language_ranking_keeps_fallbacks_after_supported_models() {
    let order = |language| {
        ranked(Some(language), |_| true)
            .into_iter()
            .map(|m| m.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(Language::English)[0], ModelId::CohereNano);
    assert_eq!(
        order(Language::Swedish),
        [
            ModelId::ParakeetUltra,
            ModelId::WhisperLargeV3Turbo,
            ModelId::CohereNano
        ]
    );
    assert_eq!(order(Language::Norwegian)[0], ModelId::WhisperLargeV3Turbo);
    assert_eq!(order(Language::Cantonese)[0], ModelId::WhisperLargeV3Turbo);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn installed_models_need_memory_but_do_not_need_room_for_a_second_copy() {
    use editor_speech::download::Capacity;
    let limits = Capacity {
        memory: Some(800_000_000),
        space: Some(600_000_000),
    };
    let models = ranked(Some(Language::Swedish), |model| {
        limits.fits(*model, model.id != ModelId::CohereNano)
    });
    assert_eq!(
        models.into_iter().map(|model| model.id).collect::<Vec<_>>(),
        [ModelId::ParakeetUltra, ModelId::CohereNano]
    );
    let full = Capacity {
        space: Some(0),
        memory: None,
    };
    assert_eq!(ranked(None, |model| full.fits(*model, false)), []);
}
