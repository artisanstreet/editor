use base64::{Engine as _, engine::general_purpose::STANDARD};
use release_signature::ReleaseKey;
use ring::{
    digest::{Context, SHA256},
    signature::{ED25519, UnparsedPublicKey},
};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

pub const MANIFEST: &str = "release.json";
pub const MANIFEST_SIGNATURE: &str = "release.json.sig";
const MANIFEST_LIMIT: u64 = 1024 * 1024;
const SIGNATURE_LIMIT: u64 = 4 * 1024;
pub const RELEASE_KEY: &str = match option_env!("ARTISAN_RELEASE_PUBLIC_KEY_HEX") {
    Some(key) if !key.trim_ascii().is_empty() => key.trim_ascii(),
    Some(_) | None => "400a4b35cffdfa088227b9824176affb37b807fb26eb3c59b48ae56fbf5e4d8b",
};
const NEXT_RELEASE_KEY: Option<&str> = match option_env!("ARTISAN_RELEASE_NEXT_PUBLIC_KEY_HEX") {
    Some(key) if !key.trim_ascii().is_empty() => Some(key.trim_ascii()),
    Some(_) | None => None,
};

pub type Digest = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Application {
    Forge,
    Computer,
}

impl Application {
    const fn program(self) -> &'static str {
        match self {
            Self::Forge => "forge",
            Self::Computer => "artisan-computer",
        }
    }

    fn place(self, system: System) -> PathBuf {
        let program = self.program();
        match (system, self) {
            (System::Windows, _) => PathBuf::from(format!("{program}.exe")),
            (System::Macos, Self::Computer) => {
                Path::new("Artisan Remote Desktop.app/Contents/MacOS").join(program)
            }
            (System::Macos, Self::Forge) | (System::Linux, _) => PathBuf::from(program),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum System {
    Linux,
    Macos,
    Windows,
}

impl System {
    const HERE: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Macos
    } else {
        Self::Linux
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ground {
    Installed,
    Release,
}

#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    #[error("read the installed version {version:?}")]
    Version {
        version: String,
        #[source]
        source: semver::Error,
    },
    #[error("the installation has no {}", path.display())]
    Missing { path: PathBuf },
    #[error("the installation has {} besides {}", extra.display(), path.display())]
    Twice { path: PathBuf, extra: PathBuf },
    #[error("read the installed programs at {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("understand the installed programs at {path}")]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("save the installed programs at {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum AdmissionError {
    #[error("read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} is not an ordinary file")]
    NotAFile { path: PathBuf },
    #[error("{path} is larger than {limit} bytes")]
    TooLarge { path: PathBuf, limit: u64 },
    #[error("understand the signature {path}")]
    Signature {
        path: PathBuf,
        #[source]
        source: base64::DecodeError,
    },
    #[error("check the ML-DSA-65 signature of {path}")]
    Unsealed {
        path: PathBuf,
        #[source]
        source: release_signature::SealError,
    },
    #[error("{path} was not signed by Artisan")]
    Forged { path: PathBuf },
    #[error("understand the signed release {path}")]
    Manifest {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("release {release} is older than the installed service {installed}")]
    Older {
        release: Version,
        installed: Version,
    },
    #[error("release {release} does not contain this {}", application.program())]
    Unlisted {
        release: Version,
        application: Application,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installed {
    version: Version,
    programs: Programs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Programs {
    forge: Hash,
    computer: Hash,
}

impl Programs {
    const fn of(&self, application: Application) -> Digest {
        match application {
            Application::Forge => self.forge.0,
            Application::Computer => self.computer.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
struct Hash(Digest);

impl From<Hash> for String {
    fn from(hash: Hash) -> Self {
        hex::encode(hash.0)
    }
}

impl TryFrom<String> for Hash {
    type Error = hex::FromHexError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let mut digest = [0; 32];
        hex::decode_to_slice(text, &mut digest)?;
        Ok(Self(digest))
    }
}

#[derive(Deserialize)]
struct Release {
    version: Version,
    programs: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    app: String,
    os: String,
    arch: String,
    sha256: Hash,
}

pub fn digest(file: &File) -> io::Result<Digest> {
    #[cfg(unix)]
    use std::os::unix::fs::FileExt as _;
    #[cfg(windows)]
    use std::os::windows::fs::FileExt as _;
    let mut context = Context::new(&SHA256);
    let mut buffer = vec![0; 1 << 20];
    let mut offset = 0;
    loop {
        #[cfg(unix)]
        let read = file.read_at(&mut buffer, offset);
        #[cfg(windows)]
        let read = file.seek_read(&mut buffer, offset);
        let count = match read {
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if count == 0 {
            break;
        }
        context.update(&buffer[..count]);
        offset += count as u64;
    }
    Ok(context
        .finish()
        .as_ref()
        .try_into()
        .expect("invariant: a SHA-256 hash has 32 bytes"))
}

fn installed(
    application: Application,
    system: System,
    digests: &BTreeMap<PathBuf, Digest>,
) -> Result<Hash, RecordError> {
    let path = application.place(system);
    let Some(digest) = digests.get(&path) else {
        return Err(RecordError::Missing { path });
    };
    let name = path
        .file_name()
        .expect("invariant: an installed program has a name");
    if let Some(extra) = digests.keys().find(|other| {
        **other != path
            && other
                .file_name()
                .is_some_and(|other| other.eq_ignore_ascii_case(name))
    }) {
        return Err(RecordError::Twice {
            extra: extra.clone(),
            path,
        });
    }
    Ok(Hash(*digest))
}

impl Installed {
    pub fn of(version: &str, digests: &BTreeMap<PathBuf, Digest>) -> Result<Self, RecordError> {
        let version = version.parse().map_err(|source| RecordError::Version {
            version: version.to_owned(),
            source,
        })?;
        let programs = Programs {
            forge: installed(Application::Forge, System::HERE, digests)?,
            computer: installed(Application::Computer, System::HERE, digests)?,
        };
        Ok(Self { version, programs })
    }

    pub fn load(path: &Path) -> Result<Self, RecordError> {
        let bytes = std::fs::read(path).map_err(|source| RecordError::Read {
            path: path.to_owned(),
            source,
        })?;
        serde_json::from_slice(&bytes).map_err(|source| RecordError::Decode {
            path: path.to_owned(),
            source,
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), RecordError> {
        let bytes =
            serde_json::to_vec_pretty(self).expect("invariant: installed programs serialize");
        let next = path.with_extension("next");
        let write = || {
            let mut file = File::create(&next)?;
            file.write_all(&bytes)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                file.set_permissions(std::fs::Permissions::from_mode(0o644))?;
            }
            file.sync_all()?;
            std::fs::rename(&next, path)
        };
        write().map_err(|source| RecordError::Write {
            path: path.to_owned(),
            source,
        })
    }
}

#[cfg(windows)]
fn open_without_following(path: &Path) -> io::Result<File> {
    Ok(crate::local_file::open(path)?)
}

#[cfg(unix)]
fn open_without_following(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    #[cfg(target_os = "linux")]
    let flags = {
        use rustix::fs::OFlags;
        (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits().cast_signed()
    };
    #[cfg(target_os = "macos")]
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
}

fn read_once(path: &Path, limit: u64) -> Result<Vec<u8>, AdmissionError> {
    let failed = |source| AdmissionError::Read {
        path: path.to_owned(),
        source,
    };
    let file = open_without_following(path).map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(AdmissionError::NotAFile {
            path: path.to_owned(),
        });
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > limit {
        return Err(AdmissionError::TooLarge {
            path: path.to_owned(),
            limit,
        });
    }
    Ok(bytes)
}

fn compiled_keys() -> Vec<Digest> {
    std::iter::once(RELEASE_KEY)
        .chain(NEXT_RELEASE_KEY)
        .map(|key| {
            let mut bytes = [0; 32];
            hex::decode_to_slice(key, &mut bytes)
                .expect("invariant: a release key is 32 bytes of hex");
            bytes
        })
        .collect()
}

fn signed_release(
    folder: &Path,
    keys: &[Digest],
    seal: &ReleaseKey,
) -> Result<Release, AdmissionError> {
    let path = folder.join(MANIFEST);
    let signature_path = folder.join(MANIFEST_SIGNATURE);
    let manifest = read_once(&path, MANIFEST_LIMIT)?;
    let signature = read_once(&signature_path, SIGNATURE_LIMIT)?;
    let signature =
        STANDARD
            .decode(signature.trim_ascii())
            .map_err(|source| AdmissionError::Signature {
                path: signature_path,
                source,
            })?;
    let signed = keys.iter().any(|key| {
        UnparsedPublicKey::new(&ED25519, key)
            .verify(&manifest, &signature)
            .is_ok()
    });
    if !signed {
        return Err(AdmissionError::Forged { path });
    }
    if let Err(source) = seal.verify(&manifest) {
        return Err(AdmissionError::Unsealed { path, source });
    }
    serde_json::from_slice(&manifest).map_err(|source| AdmissionError::Manifest { path, source })
}

#[derive(Debug)]
pub struct Admissions {
    installed: Installed,
    keys: Vec<Digest>,
    seal: ReleaseKey,
    admitted: Mutex<BTreeMap<(Application, Digest), Version>>,
}

impl Admissions {
    #[must_use]
    pub fn new(installed: Installed) -> Self {
        Self::trusting(installed, compiled_keys(), ReleaseKey::compiled())
    }

    fn trusting(installed: Installed, keys: Vec<Digest>, seal: ReleaseKey) -> Self {
        Self {
            installed,
            keys,
            seal,
            admitted: Mutex::default(),
        }
    }

    pub fn load(record: &Path) -> Result<Self, RecordError> {
        Installed::load(record).map(Self::new)
    }

    pub fn admit(
        &self,
        application: Application,
        running: &Digest,
        folder: &Path,
    ) -> Result<Ground, AdmissionError> {
        if self.installed.programs.of(application) == *running {
            return Ok(Ground::Installed);
        }
        let entry = (application, *running);
        if self
            .admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&entry)
        {
            return Ok(Ground::Release);
        }
        let release = signed_release(folder, &self.keys, &self.seal)?;
        if release
            .version
            .cmp_precedence(&self.installed.version)
            .is_lt()
        {
            return Err(AdmissionError::Older {
                release: release.version,
                installed: self.installed.version.clone(),
            });
        }
        let listed = release.programs.iter().any(|listed| {
            listed.app == application.program()
                && listed.os == std::env::consts::OS
                && listed.arch == std::env::consts::ARCH
                && listed.sha256.0 == *running
        });
        if !listed {
            return Err(AdmissionError::Unlisted {
                release: release.version,
                application,
            });
        }
        tracing::info!(
            program = application.program(),
            version = %release.version,
            "admit a program from a signed release"
        );
        self.admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(entry, release.version);
        Ok(Ground::Release)
    }
}

#[cfg(test)]
#[path = "../../tests/broker/admission.rs"]
mod tests;
