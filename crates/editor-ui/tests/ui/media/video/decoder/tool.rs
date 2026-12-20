use super::{Layout, Tool, locate};
use std::ffi::OsString;
use std::path::Path;

fn found(tool: Tool, executable: &str, layout: Layout, suffix: &str, present: &[&str]) -> OsString {
    locate(tool, Some(Path::new(executable)), layout, suffix, |path| {
        present.iter().any(|file| Path::new(file) == path)
    })
}

#[test]
fn a_decoder_beside_the_editor_wins_over_the_app_resources_and_path() {
    let app = "/Applications/Artisan Editor.app/Contents/MacOS/artisan-editor";
    let beside = "/Applications/Artisan Editor.app/Contents/MacOS/ffprobe";
    let resources = "/Applications/Artisan Editor.app/Contents/Resources/ffprobe";
    for (present, expected) in [
        (vec![beside, resources], beside),
        (vec![resources], resources),
        (vec![], "ffprobe"),
    ] {
        assert_eq!(
            found(Tool::Ffprobe, app, Layout::AppBundle, "", &present),
            OsString::from(expected),
            "{present:?}"
        );
    }
}

#[test]
fn only_an_app_bundle_looks_in_resources_and_windows_names_carry_their_suffix() {
    let resources = "/opt/artisan/Resources/ffmpeg";
    assert_eq!(
        found(
            Tool::Ffmpeg,
            "/opt/artisan/bin/artisan-editor",
            Layout::Loose,
            "",
            &[resources]
        ),
        OsString::from("ffmpeg")
    );
    let windows = "/Programs/Artisan/ffmpeg.exe";
    assert_eq!(
        found(
            Tool::Ffmpeg,
            "/Programs/Artisan/artisan-editor.exe",
            Layout::Loose,
            ".exe",
            &[windows],
        ),
        OsString::from(windows)
    );
}

#[test]
fn without_its_own_path_the_editor_uses_the_decoder_on_path() {
    assert_eq!(
        locate(Tool::Ffmpeg, None, Layout::AppBundle, "", |_| true),
        OsString::from("ffmpeg")
    );
}
