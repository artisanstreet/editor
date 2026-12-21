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

fn pack(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn packaged_tools_survive_playback_and_are_removed_when_the_last_clip_closes() {
    use artisan_payload::Payload;
    use std::sync::Arc;
    let decoder = pack(b"local decoder");
    let probe = pack(b"local probe");
    let first =
        Arc::new(super::Programs::prepare(Payload::new(&decoder), Payload::new(&probe)).unwrap());
    let other = Arc::clone(&first);
    let path = first.program(Tool::Ffmpeg);
    let directory = Path::new(&path).parent().unwrap();
    drop(first);
    assert_eq!(std::fs::read(&path).unwrap(), b"local decoder");
    assert_eq!(
        std::fs::read(other.program(Tool::Ffprobe)).unwrap(),
        b"local probe"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(directory).unwrap().permissions().mode() & 0o077,
            0
        );
        assert_ne!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o100,
            0
        );
    }
    drop(other);
    assert!(!directory.exists());
}

#[test]
fn a_broken_or_incomplete_payload_never_runs_an_unrelated_program_on_path() {
    use super::{PrepareError, Programs};
    use artisan_payload::{Payload, WritePayloadError};
    let decoder = pack(b"decoder");
    for (bad, absent) in [(b"not gzip".as_slice(), false), (b"".as_slice(), true)] {
        let Err(PrepareError::Unpack(error)) =
            Programs::prepare(Payload::new(&decoder), Payload::new(bad))
        else {
            panic!("accepted a decoder without its probe");
        };
        let path = match error {
            WritePayloadError::Unpack { path, .. } => {
                assert!(!absent);
                path
            }
            WritePayloadError::Absent { path } => {
                assert!(absent);
                path
            }
            other @ (WritePayloadError::Create { .. } | WritePayloadError::MakeRunnable { .. }) => {
                panic!("{other:?}")
            }
        };
        assert!(!path.parent().unwrap().exists());
    }
}
