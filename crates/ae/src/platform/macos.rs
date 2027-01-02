use crate::paths::{self, LocateError};
use crate::release;
use crate::service::escaped;
use crate::sys::{self, RemoveError, RunError, WriteError};
use artisan_paths::{App, EnvPathError, RootError, launcher};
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
    #[error("create {}", path.display())]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write the Editor's app bundle")]
    Write(#[from] WriteError),
    #[error("copy the Editor at {} to {}", editor.display(), program.display())]
    Copy {
        editor: PathBuf,
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write {}", path.display())]
    Resource {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unpack {} into the Editor's app bundle", archive.display())]
    Unpack {
        archive: PathBuf,
        #[source]
        source: RunError,
    },
    #[error("seal the Editor's app bundle {}", bundle.display())]
    Seal {
        bundle: PathBuf,
        #[source]
        source: RunError,
    },
    #[error("move {} to {}", from.display(), to.display())]
    Move {
        from: PathBuf,
        to: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("put the previous {} back after the new one could not be moved in place: {failed}", bundle.display())]
    PutBack {
        bundle: PathBuf,
        failed: Box<Self>,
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
    #[error("find out which Editor the app opens")]
    Inspect(#[source] RootError),
    #[error("unregister {} from Launch Services", bundle.display())]
    Unregister {
        bundle: PathBuf,
        #[source]
        source: RunError,
    },
    #[error(transparent)]
    Remove(#[from] RemoveError),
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

fn assemble(bundle: &Path, editor: &Path, version: &str) -> Result<(), InstallBundleError> {
    let contents = bundle.join("Contents");
    let resources = contents.join("Resources");
    let program = launcher::program(bundle);
    sys::write(&contents.join("Info.plist"), &info_plist(version))?;
    for dir in [contents.join("MacOS"), resources.clone()] {
        std::fs::create_dir_all(&dir)
            .map_err(|source| InstallBundleError::CreateDir { path: dir, source })?;
    }
    std::fs::copy(editor, &program).map_err(|source| InstallBundleError::Copy {
        editor: editor.to_owned(),
        program: program.clone(),
        source,
    })?;
    let extra = editor.with_file_name(release::EDITOR_CONTENTS);
    if extra.is_file() {
        sys::run(
            "/usr/bin/tar",
            &[
                "-xf",
                &extra.to_string_lossy(),
                "-C",
                &contents.to_string_lossy(),
            ],
        )
        .map_err(|source| InstallBundleError::Unpack {
            archive: extra,
            source,
        })?;
    }
    for (path, bytes) in [
        (resources.join(format!("{ICON_NAME}.icns")), ICON),
        (resources.join("Assets.car"), ASSET_CATALOG),
        (
            launcher::record(bundle),
            editor.as_os_str().as_encoded_bytes(),
        ),
    ] {
        std::fs::write(&path, bytes)
            .map_err(|source| InstallBundleError::Resource { path, source })?;
    }
    let seal = |args: &[&str]| {
        sys::run("/usr/bin/codesign", args).map_err(|source| InstallBundleError::Seal {
            bundle: bundle.to_owned(),
            source,
        })
    };
    let target = bundle.to_string_lossy();
    seal(&["--force", "--sign", "-", "--timestamp=none", &target])?;
    seal(&["--verify", "--strict", &target])
}

fn move_to(from: &Path, to: &Path) -> Result<(), InstallBundleError> {
    std::fs::rename(from, to).map_err(|source| InstallBundleError::Move {
        from: from.to_owned(),
        to: to.to_owned(),
        source,
    })
}

fn swap_in(fresh: &Path, bundle: &Path, aside: &Path) -> Result<(), InstallBundleError> {
    let replaces = match bundle.symlink_metadata() {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(source) => {
            return Err(InstallBundleError::Move {
                from: bundle.to_owned(),
                to: aside.to_owned(),
                source,
            });
        }
    };
    if replaces {
        move_to(bundle, aside)?;
    }
    move_to(fresh, bundle).map_err(|failed| {
        if !replaces {
            return failed;
        }
        match std::fs::rename(aside, bundle) {
            Ok(()) => failed,
            Err(source) => InstallBundleError::PutBack {
                bundle: bundle.to_owned(),
                failed: Box::new(failed),
                source,
            },
        }
    })
}

pub(crate) fn install_bundle() -> Result<(), InstallBundleError> {
    let editor = paths::binary(App::Editor)?;
    let bundle = launcher::bundle().map_err(InstallBundleError::Home)?;
    let applications = bundle
        .parent()
        .expect("invariant: the Editor's app bundle lives in the Applications folder");
    let staging = std::fs::create_dir_all(applications)
        .and_then(|()| {
            tempfile::Builder::new()
                .prefix(".artisan-editor-")
                .tempdir_in(applications)
        })
        .map_err(|source| InstallBundleError::CreateDir {
            path: applications.to_owned(),
            source,
        })?;
    let fresh = staging.path().join(launcher::BUNDLE);
    assemble(&fresh, &editor, env!("CARGO_PKG_VERSION"))?;
    swap_in(&fresh, &bundle, &staging.path().join("previous.app"))?;
    sys::run(LSREGISTER, &["-f", &bundle.to_string_lossy()]).map_err(|source| {
        InstallBundleError::Register {
            bundle: bundle.clone(),
            source,
        }
    })
}

pub(crate) fn remove_bundle() -> Result<(), RemoveBundleError> {
    let editor = paths::binary(App::Editor)?;
    let bundle = launcher::bundle().map_err(RemoveBundleError::Home)?;
    if !launcher::starts(&bundle, &editor).map_err(RemoveBundleError::Inspect)? {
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
         \t<key>NSAudioCaptureUsageDescription</key><string>Groove follows audio playing on this Mac to animate your Daemon avatar.</string>\n\
         \t<key>NSMicrophoneUsageDescription</key><string>Artisan Editor transcribes speech on this Mac when you test your microphone or dictate a message.</string>\n\
         \t<key>NSSupportsAutomaticGraphicsSwitching</key><true/>\n\
         </dict>\n</plist>\n",
        executable = escaped(&App::Editor.binary_name_on("macos")),
        version = escaped(version),
    )
}

#[cfg(test)]
#[path = "../../tests/platform/macos.rs"]
mod tests;
