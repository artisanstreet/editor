use artisan_payload::{Payload, WritePayloadError};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use tempfile::TempDir;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui::media::video) enum Tool {
    Ffmpeg,
    Ffprobe,
}

#[derive(Debug, thiserror::Error)]
pub(in crate::ui::media::video) enum PrepareError {
    #[error("create the video decoder directory at {}", path.display())]
    Directory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unpack the video decoder")]
    Unpack(#[from] WritePayloadError),
}

pub(super) enum Programs {
    Installed,
    Embedded(TempDir),
}

impl Programs {
    pub(super) fn shared() -> Result<Arc<Self>, PrepareError> {
        static PROGRAMS: Mutex<Weak<Programs>> = Mutex::new(Weak::new());
        let mut programs = PROGRAMS
            .lock()
            .expect("invariant: video decoder staging never panics");
        if let Some(ready) = programs.upgrade() {
            return Ok(ready);
        }
        let ready = Arc::new(Self::prepare(
            artisan_payload::payload!("ffmpeg.gz"),
            artisan_payload::payload!("ffprobe.gz"),
        )?);
        *programs = Arc::downgrade(&ready);
        Ok(ready)
    }

    fn prepare(decoder: Payload<'_>, probe: Payload<'_>) -> Result<Self, PrepareError> {
        if !decoder.present() && !probe.present() {
            return Ok(Self::Installed);
        }
        let root = std::env::temp_dir();
        let mut builder = tempfile::Builder::new();
        builder.prefix("artisan-video-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let folder = builder
            .tempdir_in(&root)
            .map_err(|source| PrepareError::Directory { path: root, source })?;
        let programs = Self::Embedded(folder);
        for (tool, payload) in [(Tool::Ffmpeg, decoder), (Tool::Ffprobe, probe)] {
            payload.write_program(Path::new(&programs.program(tool)))?;
        }
        Ok(programs)
    }

    pub(super) fn program(&self, tool: Tool) -> OsString {
        match self {
            Self::Installed => tool.program().clone(),
            Self::Embedded(folder) => folder
                .path()
                .join(format!("{}{}", tool.stem(), std::env::consts::EXE_SUFFIX))
                .into_os_string(),
        }
    }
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

    fn program(self) -> &'static OsString {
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
