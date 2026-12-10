use crate::paths::{self, LocateError};
use crate::sys::{self, RemoveError, RunError, WriteError};
use artisan_paths::{App, EnvPathError};
use std::path::{Path, PathBuf};

const BUNDLE: &str = "Artisan Editor.app";
const IDENTIFIER: &str = "com.artisanstreet.editor";
const ICON_NAME: &str = "artisan-editor";
const ICON: &[u8] = include_bytes!("../../../editor-assets/app/artisan-editor.ico");
const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

#[derive(Debug, thiserror::Error)]
pub(crate) enum InstallBundleError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("find the home folder")]
    Home(#[source] EnvPathError),
    #[error("clear the previous {}", path.display())]
    Clear {
        path: PathBuf,
        #[source]
        source: RemoveError,
    },
    #[error("create {}", path.display())]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write the Editor's app bundle")]
    Write(#[from] WriteError),
    #[error("link {} to the Editor at {}", link.display(), editor.display())]
    Link {
        link: PathBuf,
        editor: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write the Editor's icon source {}", path.display())]
    IconSource {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("convert the Editor's icon for macOS")]
    Icon(#[source] RunError),
    #[error("remove the Editor's icon source {}", path.display())]
    IconCleanup {
        path: PathBuf,
        #[source]
        source: RemoveError,
    },
    #[error("register {} with Launch Services", bundle.display())]
    Register {
        bundle: PathBuf,
        #[source]
        source: RunError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RemoveBundleError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error("find the home folder")]
    Home(#[source] EnvPathError),
    #[error("look at {}", path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unregister {} from Launch Services", bundle.display())]
    Unregister {
        bundle: PathBuf,
        #[source]
        source: RunError,
    },
    #[error(transparent)]
    Remove(#[from] RemoveError),
}

pub(crate) fn bundle() -> Result<PathBuf, EnvPathError> {
    Ok(artisan_paths::home()?.join("Applications").join(BUNDLE))
}

fn program(bundle: &Path) -> PathBuf {
    bundle
        .join("Contents/MacOS")
        .join(App::Editor.binary_name_on("macos"))
}

pub(crate) fn install_bundle() -> Result<(), InstallBundleError> {
    let editor = paths::binary(App::Editor)?;
    let bundle = bundle().map_err(InstallBundleError::Home)?;
    sys::remove(&bundle).map_err(|source| InstallBundleError::Clear {
        path: bundle.clone(),
        source,
    })?;
    let contents = bundle.join("Contents");
    sys::write(
        &contents.join("Info.plist"),
        &info_plist(env!("CARGO_PKG_VERSION")),
    )?;
    let link = program(&bundle);
    let resources = contents.join("Resources");
    for dir in [contents.join("MacOS"), resources.clone()] {
        std::fs::create_dir_all(&dir)
            .map_err(|source| InstallBundleError::CreateDir { path: dir, source })?;
    }
    std::os::unix::fs::symlink(&editor, &link).map_err(|source| InstallBundleError::Link {
        link: link.clone(),
        editor: editor.clone(),
        source,
    })?;
    let source = resources.join(format!("{ICON_NAME}.ico"));
    std::fs::write(&source, ICON).map_err(|error| InstallBundleError::IconSource {
        path: source.clone(),
        source: error,
    })?;
    let icon = resources.join(format!("{ICON_NAME}.icns"));
    sys::run(
        "sips",
        &[
            "-s",
            "format",
            "icns",
            &source.to_string_lossy(),
            "--out",
            &icon.to_string_lossy(),
        ],
    )
    .map_err(InstallBundleError::Icon)?;
    sys::remove(&source).map_err(|error| InstallBundleError::IconCleanup {
        path: source.clone(),
        source: error,
    })?;
    sys::run(LSREGISTER, &["-f", &bundle.to_string_lossy()]).map_err(|source| {
        InstallBundleError::Register {
            bundle: bundle.clone(),
            source,
        }
    })
}

pub(crate) fn remove_bundle() -> Result<(), RemoveBundleError> {
    let bundle = bundle().map_err(RemoveBundleError::Home)?;
    let link = program(&bundle);
    let target = match std::fs::read_link(&link) {
        Ok(target) => target,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(RemoveBundleError::Inspect { path: link, source });
        }
    };
    if target != paths::binary(App::Editor)? {
        return Ok(());
    }
    sys::run(LSREGISTER, &["-u", &bundle.to_string_lossy()]).map_err(|source| {
        RemoveBundleError::Unregister {
            bundle: bundle.clone(),
            source,
        }
    })?;
    Ok(sys::remove(&bundle)?)
}

fn info_plist(version: &str) -> String {
    let escaped = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>CFBundleDevelopmentRegion</key><string>en</string>\n\
         \t<key>CFBundleDisplayName</key><string>Artisan Editor</string>\n\
         \t<key>CFBundleExecutable</key><string>{executable}</string>\n\
         \t<key>CFBundleIconFile</key><string>{ICON_NAME}</string>\n\
         \t<key>CFBundleIdentifier</key><string>{IDENTIFIER}</string>\n\
         \t<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>\n\
         \t<key>CFBundleName</key><string>Artisan Editor</string>\n\
         \t<key>CFBundlePackageType</key><string>APPL</string>\n\
         \t<key>CFBundleShortVersionString</key><string>{version}</string>\n\
         \t<key>CFBundleVersion</key><string>{version}</string>\n\
         \t<key>CFBundleURLTypes</key>\n\t<array>\n\t\t<dict>\n\
         \t\t\t<key>CFBundleURLName</key><string>Artisan link</string>\n\
         \t\t\t<key>CFBundleURLSchemes</key><array><string>artisan</string></array>\n\
         \t\t</dict>\n\t</array>\n\
         \t<key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>\n\
         \t<key>LSMinimumSystemVersion</key><string>14.0</string>\n\
         \t<key>NSHighResolutionCapable</key><true/>\n\
         \t<key>NSSupportsAutomaticGraphicsSwitching</key><true/>\n\
         </dict>\n</plist>\n",
        executable = escaped(&App::Editor.binary_name_on("macos")),
        version = escaped(version),
    )
}
