use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::media::video) enum Tool {
    Ffmpeg,
    Ffprobe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    Loose,
    AppBundle,
}

const LAYOUT: Layout = if cfg!(target_os = "macos") {
    Layout::AppBundle
} else {
    Layout::Loose
};

static EXECUTABLE: LazyLock<Option<PathBuf>> = LazyLock::new(|| match std::env::current_exe() {
    Ok(path) => Some(path),
    Err(error) => {
        tracing::debug!(%error, "find the Editor's own path to look for a bundled video decoder");
        None
    }
});

impl Tool {
    const fn stem(self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg",
            Self::Ffprobe => "ffprobe",
        }
    }

    pub(in crate::ui::media::video) fn program(self) -> &'static OsString {
        static FFMPEG: LazyLock<OsString> = LazyLock::new(|| Tool::Ffmpeg.installed());
        static FFPROBE: LazyLock<OsString> = LazyLock::new(|| Tool::Ffprobe.installed());
        match self {
            Self::Ffmpeg => &FFMPEG,
            Self::Ffprobe => &FFPROBE,
        }
    }

    fn installed(self) -> OsString {
        locate(
            self,
            EXECUTABLE.as_deref(),
            LAYOUT,
            std::env::consts::EXE_SUFFIX,
            Path::is_file,
        )
    }
}

fn bundled(
    tool: Tool,
    executable: &Path,
    layout: Layout,
    suffix: &str,
) -> impl Iterator<Item = PathBuf> {
    let name = format!("{}{suffix}", tool.stem());
    let folder = executable.parent();
    let beside = folder.map(|folder| folder.join(&name));
    let resources = folder
        .filter(|_| layout == Layout::AppBundle)
        .and_then(Path::parent)
        .map(|contents| contents.join("Resources").join(&name));
    beside.into_iter().chain(resources)
}

fn locate(
    tool: Tool,
    executable: Option<&Path>,
    layout: Layout,
    suffix: &str,
    exists: impl Fn(&Path) -> bool,
) -> OsString {
    executable
        .into_iter()
        .flat_map(|executable| bundled(tool, executable, layout, suffix))
        .find(|candidate| exists(candidate))
        .map_or_else(|| tool.stem().into(), PathBuf::into_os_string)
}

#[cfg(test)]
#[path = "../../../../../tests/ui/media/video/decoder/tool.rs"]
mod tests;
