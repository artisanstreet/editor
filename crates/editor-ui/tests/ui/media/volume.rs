use super::*;

#[test]
fn reopening_a_muted_video_restores_the_last_audible_level_on_unmute() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("video-volume.json");
    let level = Volume::default().at(37);
    config_file::write(&path, &level.at(0).at(0)).unwrap();
    let saved = config_file::read::<Volume>(&path).unwrap();
    assert_eq!(saved.percent(), 0);
    assert_eq!(saved.toggle().percent(), 37);
    assert_eq!(saved.at(58).percent(), 58);
}

#[test]
fn dragging_down_to_silence_preserves_the_level_from_before_the_drag() {
    let origin = Volume::default().at(63);
    assert_eq!(origin.at_height(-10.0, 80.0).percent(), 100);
    assert_eq!(origin.at_height(60.0, 80.0).percent(), 25);
    let silent = origin.at_height(95.0, 80.0);
    assert_eq!(silent.percent(), 0);
    assert_eq!(silent.toggle().percent(), 63);
}
