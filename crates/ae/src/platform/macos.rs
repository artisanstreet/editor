use crate::paths::{self, LocateError};
use crate::sys::{self, RemoveError, RunError, WriteError};
use artisan_paths::{App, EnvPathError};
use std::path::{Path, PathBuf};

const IDENTIFIER: &str = "com.artisanstreet.editor";
const ICON_NAME: &str = "artisan-editor";
const ICON: &[u8] = include_bytes!("../../../editor-assets/app/macos/artisan-editor.icns");
const ASSET_CATALOG: &[u8] = include_bytes!("../../../editor-assets/app/macos/Assets.car");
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
    #[error("write the Editor's icon {}", path.display())]
    Icon {
        path: PathBuf,
        #[source]
        source: std::io::Error,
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
    Ok(artisan_paths::home()?
        .join("Applications")
        .join(crate::release::MAC_APP))
}

pub(super) fn program(bundle: &Path) -> PathBuf {
    bundle
        .join("Contents/MacOS")
        .join(App::Editor.binary_name_on("macos"))
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum SignEditorError {
    #[error("sign the standalone Editor at {}", path.display())]
    Sign {
        path: PathBuf,
        #[source]
        source: RunError,
    },
    #[error("verify the standalone Editor at {}", path.display())]
    Verify {
        path: PathBuf,
        #[source]
        source: RunError,
    },
}

pub(crate) fn sign_editor(path: &Path) -> Result<(), SignEditorError> {
    let program = path.to_string_lossy();
    sys::run(
        "/usr/bin/codesign",
        &[
            "--force",
            "--sign",
            "-",
            "--timestamp=none",
            "--identifier",
            IDENTIFIER,
            &program,
        ],
    )
    .map_err(|source| SignEditorError::Sign {
        path: path.to_owned(),
        source,
    })?;
    sys::run("/usr/bin/codesign", &["--verify", "--strict", &program]).map_err(|source| {
        SignEditorError::Verify {
            path: path.to_owned(),
            source,
        }
    })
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
    for (path, bytes) in [
        (resources.join(format!("{ICON_NAME}.icns")), ICON),
        (resources.join("Assets.car"), ASSET_CATALOG),
    ] {
        std::fs::write(&path, bytes).map_err(|source| InstallBundleError::Icon { path, source })?;
    }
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

pub(super) fn info_plist(version: &str) -> String {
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
         \t<key>CFBundleIconName</key><string>{ICON_NAME}</string>\n\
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
         \t<key>NSMicrophoneUsageDescription</key><string>Artisan Editor transcribes speech on this Mac when you test your microphone or dictate a message.</string>\n\
         \t<key>NSSupportsAutomaticGraphicsSwitching</key><true/>\n\
         </dict>\n</plist>\n",
        executable = escaped(&App::Editor.binary_name_on("macos")),
        version = escaped(version),
    )
}
