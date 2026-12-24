pub mod launcher;
mod layout;
mod listen;
mod migration;
pub mod private;

pub use layout::{Paths, RuntimeError, RuntimePath};
pub use listen::{BindError, ForgeListen, ForgeListenError, Listening, RecordError, forge_listen};
pub use migration::MigrationError;

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum App {
    Ae,
    Forge,
    Editor,
}

impl App {
    pub const ALL: [Self; 3] = [Self::Ae, Self::Forge, Self::Editor];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Ae => "ae",
            Self::Forge => "forge",
            Self::Editor => "editor",
        }
    }

    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Ae => "ae",
            Self::Forge => "Forge",
            Self::Editor => "Artisan Editor",
        }
    }

    #[must_use]
    pub fn binary_name(self) -> String {
        self.binary_name_on(std::env::consts::OS)
    }

    #[must_use]
    pub fn binary_name_on(self, os: &str) -> String {
        let windows = os == "windows";
        let stem = match self {
            Self::Ae => "ae",
            Self::Forge => "forge",
            Self::Editor if windows => "Artisan Editor",
            Self::Editor => "artisan-editor",
        };
        if windows {
            format!("{stem}.exe")
        } else {
            stem.to_owned()
        }
    }

    const fn folder(self) -> &'static str {
        match (self, cfg!(any(windows, target_os = "macos"))) {
            (Self::Ae, _) => "ae",
            (Self::Forge, true) => "Forge",
            (Self::Editor, true) => "Editor",
            (Self::Forge, false) => "forge",
            (Self::Editor, false) => "editor",
        }
    }

    pub fn dir(self) -> Result<PathBuf, RootError> {
        let root = root()?;
        let legacy = self.dir_under(&root);
        let install = self.install_dir_under(&root).map_err(RootError::Default)?;
        if legacy == install || present(&install.join(self.binary_name()))? {
            return Ok(install);
        }
        Ok(if present(&legacy.join(self.binary_name()))? {
            legacy
        } else {
            install
        })
    }

    #[must_use]
    pub fn dir_under(self, root: &Path) -> PathBuf {
        root.join(self.folder())
    }

    pub fn binary(self) -> Result<PathBuf, RootError> {
        Ok(self.dir()?.join(self.binary_name()))
    }

    pub fn launcher(self) -> Result<PathBuf, RootError> {
        let binary = self.binary()?;
        if cfg!(target_os = "macos") && self == Self::Editor {
            let bundle = launcher::bundle().map_err(RootError::Default)?;
            if launcher::starts(&bundle, &binary)? {
                return Ok(launcher::program(&bundle));
            }
        }
        Ok(binary)
    }

    pub fn data(self) -> Result<PathBuf, RootError> {
        Ok(self.dir_under(&root()?).join("data"))
    }

    pub fn install_dir(self) -> Result<PathBuf, RootError> {
        self.install_dir_under(&root()?).map_err(RootError::Default)
    }

    pub fn install_dir_under(self, root: &Path) -> Result<PathBuf, EnvPathError> {
        if cfg!(target_os = "linux") && root == default_root()? {
            return Ok(self.dir_under(&home()?.join(".local/lib/artisan-street")));
        }
        Ok(self.dir_under(root))
    }

    pub fn paths(self) -> Result<Paths, RootError> {
        Paths::managed(self, self.data()?)
    }

    pub fn paths_for(self, data: &Path) -> Result<Paths, RootError> {
        if cfg!(target_os = "linux") && data.ends_with(Path::new(self.folder()).join("data")) {
            match self.data() {
                Ok(configured) if data == configured => return Paths::managed(self, configured),
                Ok(_) | Err(RootError::Default(EnvPathError::Unset { name: "HOME" })) => {}
                Err(source) => return Err(source),
            }
        }
        Ok(Paths::isolated(data.to_owned()))
    }
}

fn present(path: &Path) -> Result<bool, RootError> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(source) => Err(RootError::InspectInstall {
            path: path.to_owned(),
            source,
        }),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EnvPathError {
    #[error("{name} is not set")]
    Unset { name: &'static str },
    #[error("{name} is {}, which is not an absolute path", value.display())]
    Relative { name: &'static str, value: PathBuf },
}

#[derive(Debug, thiserror::Error)]
pub enum RootError {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error(transparent)]
    Migrate(Box<MigrationError>),
    #[error("find the default Artisan Street folder")]
    Default(#[source] EnvPathError),
    #[error("inspect the Artisan installation at {}", path.display())]
    InspectInstall {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the location pointer {}", pointer.display())]
    ReadPointer {
        pointer: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the location pointer {} is not UTF-8", pointer.display())]
    PointerNotUtf8 {
        pointer: PathBuf,
        #[source]
        source: std::string::FromUtf8Error,
    },
    #[error(
        "the location pointer {} names {}, which is not an absolute folder",
        pointer.display(),
        named.display()
    )]
    PointerNotAbsolute { pointer: PathBuf, named: PathBuf },
}

impl From<MigrationError> for RootError {
    fn from(source: MigrationError) -> Self {
        Self::Migrate(Box::new(source))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ChooseRootError {
    #[error("find the default Artisan Street folder")]
    Default(#[source] EnvPathError),
    #[error("{} is not an absolute folder", chosen.display())]
    NotAbsolute { chosen: PathBuf },
    #[error("{} is not a UTF-8 path", chosen.display())]
    NotUtf8 { chosen: PathBuf },
    #[error("create the default Artisan Street folder {}", default.display())]
    CreateDefault {
        default: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("write the location pointer {}", pointer.display())]
    WritePointer {
        pointer: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("remove the location pointer {}", pointer.display())]
    RemovePointer {
        pointer: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("remove the empty default Artisan Street folder {}", default.display())]
    RemoveDefault {
        default: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

const LOCATION: &str = "location";
const LOCATION_DRAFT: &str = "location.new";

pub fn root() -> Result<PathBuf, RootError> {
    let default = default_root().map_err(RootError::Default)?;
    if cfg!(target_os = "linux") {
        let config = location_root().map_err(RootError::Default)?;
        if let Some(chosen) = chosen_root(&config)? {
            return Ok(chosen);
        }
    }
    Ok(chosen_root(&default)?.unwrap_or(default))
}

fn location_root() -> Result<PathBuf, EnvPathError> {
    if cfg!(target_os = "linux") {
        return Ok(xdg_config()?.join("artisan-street"));
    }
    default_root()
}

pub fn default_root() -> Result<PathBuf, EnvPathError> {
    if cfg!(windows) {
        Ok(var("LOCALAPPDATA")?.join("Artisan Street"))
    } else if cfg!(target_os = "macos") {
        Ok(home()?.join("Library/Application Support/Artisan Street"))
    } else {
        Ok(xdg_data()?.join("artisan-street"))
    }
}

fn chosen_root(default: &Path) -> Result<Option<PathBuf>, RootError> {
    let pointer = default.join(LOCATION);
    let bytes = match std::fs::read(&pointer) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(RootError::ReadPointer { pointer, source }),
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(source) => return Err(RootError::PointerNotUtf8 { pointer, source }),
    };
    let named = PathBuf::from(text.trim_end_matches(['\r', '\n']));
    if named.is_absolute() {
        Ok(Some(named))
    } else {
        Err(RootError::PointerNotAbsolute { pointer, named })
    }
}

fn point(default: &Path, chosen: &Path) -> Result<(), ChooseRootError> {
    let pointer = default.join(LOCATION);
    if !chosen.is_absolute() {
        return Err(ChooseRootError::NotAbsolute {
            chosen: chosen.to_owned(),
        });
    }
    let text = chosen.to_str().ok_or_else(|| ChooseRootError::NotUtf8 {
        chosen: chosen.to_owned(),
    })?;
    private::create_directories(default).map_err(|source| ChooseRootError::CreateDefault {
        default: default.to_owned(),
        source,
    })?;
    let draft = default.join(LOCATION_DRAFT);
    std::fs::write(&draft, format!("{text}\n")).map_err(|source| {
        ChooseRootError::WritePointer {
            pointer: draft.clone(),
            source,
        }
    })?;
    std::fs::rename(&draft, &pointer)
        .map_err(|source| ChooseRootError::WritePointer { pointer, source })
}

fn forget(default: &Path) -> Result<(), ChooseRootError> {
    clear_pointer(default)?;
    match std::fs::remove_dir(default) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(())
        }
        Err(source) => Err(ChooseRootError::RemoveDefault {
            default: default.to_owned(),
            source,
        }),
    }
}

fn clear_pointer(directory: &Path) -> Result<(), ChooseRootError> {
    let pointer = directory.join(LOCATION);
    match std::fs::remove_file(&pointer) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ChooseRootError::RemovePointer { pointer, source }),
    }
}

pub fn root_pointer() -> Result<PathBuf, EnvPathError> {
    Ok(location_root()?.join(LOCATION))
}

pub fn choose_root(chosen: &Path) -> Result<(), ChooseRootError> {
    let default = default_root().map_err(ChooseRootError::Default)?;
    let pointer = location_root().map_err(ChooseRootError::Default)?;
    if default == *chosen {
        clear_pointer(&pointer)?;
        return clear_pointer(&default);
    }
    point(&pointer, chosen)
}

pub fn forget_root() -> Result<(), ChooseRootError> {
    let default = default_root().map_err(ChooseRootError::Default)?;
    let pointer = location_root().map_err(ChooseRootError::Default)?;
    if default != pointer {
        forget(&pointer)?;
    }
    forget(&default)
}

pub fn migrate_location() -> Result<(), RootError> {
    if cfg!(target_os = "linux") {
        let default = default_root().map_err(RootError::Default)?;
        let config = location_root().map_err(RootError::Default)?;
        migration::migrate_location(&default.join(LOCATION), &config.join(LOCATION))
            .map_err(|source| RootError::Migrate(Box::new(source)))?;
    }
    Ok(())
}

pub fn home() -> Result<PathBuf, EnvPathError> {
    var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}

pub fn xdg_data() -> Result<PathBuf, EnvPathError> {
    xdg_home("XDG_DATA_HOME", ".local/share")
}

pub fn xdg_config() -> Result<PathBuf, EnvPathError> {
    xdg_home("XDG_CONFIG_HOME", ".config")
}

fn xdg_home(name: &str, fallback: &str) -> Result<PathBuf, EnvPathError> {
    xdg_absolute(std::env::var_os(name)).map_or_else(|| Ok(home()?.join(fallback)), Ok)
}

fn xdg_absolute(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|path| path.is_absolute())
}

fn var(name: &'static str) -> Result<PathBuf, EnvPathError> {
    optional_var(name)?.ok_or(EnvPathError::Unset { name })
}

fn optional_var(name: &'static str) -> Result<Option<PathBuf>, EnvPathError> {
    absolute_var(name, std::env::var_os(name))
}

fn absolute_var(
    name: &'static str,
    value: Option<std::ffi::OsString>,
) -> Result<Option<PathBuf>, EnvPathError> {
    match value.filter(|value| !value.is_empty()).map(PathBuf::from) {
        None => Ok(None),
        Some(value) if value.is_absolute() => Ok(Some(value)),
        Some(value) => Err(EnvPathError::Relative { name, value }),
    }
}

#[cfg(test)]
#[path = "../tests/paths/location.rs"]
mod tests;
