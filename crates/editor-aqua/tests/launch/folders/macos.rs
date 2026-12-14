use super::{PanelError, Volume};
use objc2_foundation::NSURL;
use std::path::Path;

#[test]
fn panel_rejects_local_paths_even_when_they_begin_with_the_projection_name() {
    let volume = Volume::new(Path::new("/Volumes/Windows PC")).unwrap();
    for original in [
        "/Volumes/Windows PC backup/project",
        "/Volumes/Windows PC/../Macintosh HD",
        "/Applications",
    ] {
        let url = NSURL::from_directory_path(original).unwrap();
        assert!(
            matches!(volume.relative(&url), Err(PanelError::Outside(_))),
            "cannot resolve {original} against a remote host"
        );
    }
    let url = NSURL::from_directory_path("/Volumes/Windows PC/Program Files/Example").unwrap();
    assert_eq!(
        volume.relative(&url).unwrap(),
        Path::new("Program Files/Example")
    );
}
