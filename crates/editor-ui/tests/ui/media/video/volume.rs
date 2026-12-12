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
