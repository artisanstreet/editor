use crate::{App, RootError};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    data: PathBuf,
    layout: Layout,
}

#[derive(Clone, Debug)]
enum Layout {
    Isolated,
    #[cfg(target_os = "linux")]
    Xdg {
        config: PathBuf,
        state: PathBuf,
        cache: PathBuf,
        binaries: PathBuf,
        runtime_namespace: PathBuf,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("create the private runtime directory {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("inspect the private runtime directory {}", path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the runtime directory {} must be owned by this user with permissions 0700", path.display())]
    NotPrivate { path: PathBuf },
}

#[derive(Debug)]
pub struct RuntimePath {
    path: PathBuf,
    fallback: bool,
}

impl RuntimePath {
    pub fn into_path(self) -> PathBuf {
        self.path
    }

    pub const fn is_fallback(&self) -> bool {
        self.fallback
    }
}

impl Paths {
    pub const fn isolated(data: PathBuf) -> Self {
        Self {
            data,
            layout: Layout::Isolated,
        }
    }

    #[cfg_attr(
        not(target_os = "linux"),
        expect(
            clippy::unnecessary_wraps,
            reason = "Linux resolves XDG paths and runtime directories fallibly"
        )
    )]
    pub(crate) fn managed(app: App, data: PathBuf) -> Result<Self, RootError> {
        #[cfg(target_os = "linux")]
        {
            use sha2::{Digest, Sha256};

            let namespace = |base: Result<PathBuf, crate::EnvPathError>| {
                base.map(|base| base.join("artisan-street").join(app.id()))
                    .map_err(RootError::Default)
            };
            let account = crate::home().map_err(RootError::Default)?;
            let suffix = hex::encode(Sha256::digest(data.as_os_str().as_encoded_bytes()));
            let runtime_namespace = if data
                == app
                    .dir_under(&account.join(".local/share/artisan-street"))
                    .join("data")
            {
                PathBuf::from(app.id())
            } else {
                PathBuf::from(format!("{}-{suffix}", app.id()))
            };
            let layout = Layout::Xdg {
                config: namespace(crate::xdg_config())?,
                state: namespace(crate::xdg_home("XDG_STATE_HOME", ".local/state"))?,
                cache: namespace(crate::xdg_home("XDG_CACHE_HOME", ".cache"))?,
                binaries: account
                    .join(".local/lib/artisan-street/forge-upgrades")
                    .join(&suffix),
                runtime_namespace,
            };
            Ok(Self { data, layout })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _: App = app;
            Ok(Self::isolated(data))
        }
    }

    pub fn data(&self) -> &Path {
        &self.data
    }

    pub fn config(&self) -> &Path {
        match &self.layout {
            Layout::Isolated => &self.data,
            #[cfg(target_os = "linux")]
            Layout::Xdg { config, .. } => config,
        }
    }

    pub fn state(&self) -> &Path {
        match &self.layout {
            Layout::Isolated => &self.data,
            #[cfg(target_os = "linux")]
            Layout::Xdg { state, .. } => state,
        }
    }

    pub fn cache(&self) -> &Path {
        match &self.layout {
            Layout::Isolated => &self.data,
            #[cfg(target_os = "linux")]
            Layout::Xdg { cache, .. } => cache,
        }
    }

    pub fn uses_xdg(&self) -> bool {
        match &self.layout {
            Layout::Isolated => false,
            #[cfg(target_os = "linux")]
            Layout::Xdg { .. } => true,
        }
    }

    #[cfg_attr(
        not(target_os = "linux"),
        expect(
            clippy::unnecessary_wraps,
            reason = "Linux resolves XDG paths and runtime directories fallibly"
        )
    )]
    pub fn runtime(&self) -> Result<RuntimePath, RuntimeError> {
        match &self.layout {
            Layout::Isolated => Ok(RuntimePath {
                path: self.data.join("runtime"),
                fallback: false,
            }),
            #[cfg(target_os = "linux")]
            Layout::Xdg {
                runtime_namespace, ..
            } => linux_runtime(runtime_namespace),
        }
    }

    pub fn upgrade_binaries(&self) -> PathBuf {
        match &self.layout {
            Layout::Isolated => self.data.join("runtime/binaries"),
            #[cfg(target_os = "linux")]
            Layout::Xdg { binaries, .. } => binaries.clone(),
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_runtime(namespace: &Path) -> Result<RuntimePath, RuntimeError> {
    let uid = rustix::process::geteuid().as_raw();
    let base = crate::xdg_absolute(std::env::var_os("XDG_RUNTIME_DIR"));
    let (shared, fallback) = if let Some(base) = base {
        check_private(&base, uid)?;
        (base.join("artisan-street"), false)
    } else {
        let conventional = PathBuf::from(format!("/run/user/{uid}"));
        match check_private(&conventional, uid) {
            Ok(()) => (conventional.join("artisan-street"), true),
            Err(RuntimeError::Inspect { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                let temp = crate::xdg_absolute(Some(std::env::temp_dir().into_os_string()))
                    .unwrap_or_else(|| PathBuf::from("/tmp"));
                (temp.join(format!("artisan-street-runtime-{uid}")), true)
            }
            Err(error) => return Err(error),
        }
    };
    create_private(&shared, uid)?;
    let path = shared.join(namespace);
    create_private(&path, uid)?;
    Ok(RuntimePath { path, fallback })
}

#[cfg(target_os = "linux")]
fn create_private(path: &Path, uid: u32) -> Result<(), RuntimeError> {
    use std::os::unix::fs::DirBuilderExt as _;

    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(source) => {
            return Err(RuntimeError::Create {
                path: path.to_owned(),
                source,
            });
        }
    }
    check_private(path, uid)
}

#[cfg(target_os = "linux")]
fn check_private(path: &Path, uid: u32) -> Result<(), RuntimeError> {
    use std::os::unix::fs::MetadataExt as _;

    let info = path
        .symlink_metadata()
        .map_err(|source| RuntimeError::Inspect {
            path: path.to_owned(),
            source,
        })?;
    if info.is_dir() && info.uid() == uid && info.mode() & 0o7777 == 0o700 {
        Ok(())
    } else {
        Err(RuntimeError::NotPrivate {
            path: path.to_owned(),
        })
    }
}
