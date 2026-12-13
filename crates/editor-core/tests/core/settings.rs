use artisan_api::Switch;
use editor_core::{
    Artwork, Browser, DisplayedArtwork, Fonts, SetSettingError, SettingsSave, StoredSettingError,
    Streaming, SurfaceShading,
};
use serde_json::json;

#[test]
fn legacy_system_contrast_loads_as_an_unset_switch() {
    let directory = tempfile::tempdir().expect("temporary directory");
    std::fs::write(
        directory.path().join("settings.json"),
        br#"{"high_contrast": null}"#,
    )
    .expect("seed settings.json");
    let core = test_support::editor::core::test_core(directory.path());

    assert_eq!(
        core.settings().preferences().high_contrast,
        Switch::Unset(false)
    );
    assert!(core.settings().rejected("high_contrast").is_none());
}

#[test]
fn stored_editor_settings_read_as_typed_values_with_their_declared_defaults() {
    let directory = tempfile::tempdir().expect("temporary directory");
    std::fs::write(
        directory.path().join("settings.json"),
        br#"{
            "notifications": "yes",
            "lower_refresh_rate": true,
            "zoom": 105,
            "high_contrast": "bright",
            "reduced_motion": false,
            "streaming_mode": "swift",
            "browser": "  Helium ",
            "fonts": "system"
        }"#,
    )
    .expect("seed settings.json");
    let core = test_support::editor::core::test_core(directory.path());
    let preferences = core.settings().preferences();

    assert_eq!(preferences.notifications, Switch::Damaged(true));
    assert_eq!(preferences.lower_refresh_rate, Switch::Stored(true));
    assert_eq!(preferences.graphics_vsync, Switch::Unset(true));
    assert_eq!(
        preferences.zoom_percent, 100,
        "a scaling the Editor doesn't offer draws at actual size"
    );
    assert_eq!(preferences.high_contrast, Switch::Damaged(false));
    assert_eq!(preferences.reduced_motion, Some(false));
    assert_eq!(preferences.streaming, Streaming::Swift);
    assert_eq!(preferences.browser, Browser::Named("Helium".to_owned()));
    assert_eq!(
        preferences.fonts,
        Fonts::Spline,
        "fonts is no setting, so it doesn't choose the font set"
    );
    assert!(matches!(
        core.settings().rejected("fonts").map(|error| &**error),
        Some(StoredSettingError::Undeclared { .. })
    ));
}

#[test]
fn surface_shading_survives_reopening_and_an_invalid_change() {
    let directory = tempfile::tempdir().expect("temporary directory");
    for choice in [
        SurfaceShading::Wash,
        SurfaceShading::Original,
        SurfaceShading::Relief,
        SurfaceShading::Edge,
    ] {
        let mut core = test_support::editor::core::test_core(directory.path());
        core.set_setting("surface_shading", json!(choice.as_str()))
            .expect("save the selected surface shading");
        assert!(matches!(
            core.set_setting("surface_shading", json!("unknown")),
            Err(SetSettingError::Invalid { .. })
        ));
        assert_eq!(core.settings().preferences().surface_shading, choice);
        test_support::wait::wait_until(
            "the surface shading save",
            test_support::wait::LIVENESS,
            || {
                core.drain();
                match core.settings_save() {
                    SettingsSave::Saving => false,
                    SettingsSave::Saved => true,
                    SettingsSave::Failed(error) => panic!("saving {choice:?} failed: {error}"),
                }
            },
        );
        drop(core);
        let reopened = test_support::editor::core::test_core(directory.path());
        assert_eq!(reopened.settings().preferences().surface_shading, choice);
    }
}

#[test]
fn the_displayed_artwork_reads_as_a_bundled_work_and_falls_back_to_none() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(directory.path());
    assert_eq!(
        core.settings().preferences().displayed_artwork,
        DisplayedArtwork::None,
        "the panel stays plain until an artwork is chosen"
    );

    core.set_setting("displayed_artwork", json!("great_wave"))
        .expect("a bundled artwork is a valid choice");
    assert_eq!(
        core.settings().preferences().displayed_artwork,
        DisplayedArtwork::Shown(Artwork::GreatWave)
    );

    assert!(matches!(
        core.set_setting("displayed_artwork", json!("mona_lisa")),
        Err(SetSettingError::Invalid { .. })
    ));
    assert_eq!(
        core.settings().preferences().displayed_artwork,
        DisplayedArtwork::Shown(Artwork::GreatWave),
        "a work the Editor doesn't bundle leaves the choice unchanged"
    );
}

#[test]
fn every_declared_artwork_choice_reads_back_as_the_same_choice() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(directory.path());
    let Some(artisan_api::SettingKind::Options { values }) =
        artisan_api::setting_decl("displayed_artwork").map(|decl| decl.kind)
    else {
        unreachable!("invariant: displayed_artwork is declared with a fixed set of choices");
    };
    assert_eq!(
        values.len(),
        Artwork::ALL.len() + 1,
        "None and every bundled work"
    );
    for value in values {
        core.set_setting("displayed_artwork", json!(value))
            .expect("a declared artwork choice is valid");
        assert_eq!(
            core.settings().preferences().displayed_artwork.key(),
            *value
        );
    }
}

#[test]
fn the_editor_refuses_a_setting_it_does_not_declare_or_a_value_its_declaration_does_not_take() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut core = test_support::editor::core::test_core(directory.path());

    assert!(matches!(
        core.set_setting("text_size", json!(125)),
        Err(SetSettingError::Invalid {
            source: StoredSettingError::Undeclared { .. },
            ..
        })
    ));
    assert!(matches!(
        core.set_setting("high_contrast", json!("bright")),
        Err(SetSettingError::Invalid {
            source: StoredSettingError::Invalid { .. },
            ..
        })
    ));
    for refused in [json!(105), json!(null)] {
        assert!(matches!(
            core.set_setting("zoom", refused),
            Err(SetSettingError::Invalid { .. })
        ));
    }

    core.set_setting("zoom", json!(150))
        .expect("an offered scaling is saved");
    core.set_setting("high_contrast", json!(true))
        .expect("high contrast takes on");
    core.set_setting("reduced_motion", json!(null))
        .expect("reduced motion can follow the system again");
    core.set_setting("browser", json!(""))
        .expect("an empty browser is the system default");
    let preferences = core.settings().preferences();
    assert_eq!(preferences.zoom_percent, 150);
    assert_eq!(preferences.high_contrast, Switch::Stored(true));
    assert_eq!(preferences.reduced_motion, None);
    assert_eq!(preferences.browser, Browser::SystemDefault);
}
