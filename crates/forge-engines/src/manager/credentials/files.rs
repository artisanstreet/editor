use super::{AccessError, Login, login::MAX_BYTES};
use artisan_api::{EngineId, Secret};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const API_KEY: &str = ".artisan/api-key";
const CODEX: &str = ".codex/auth.json";
const SETTINGS: &str = ".gemini/antigravity-cli/settings.json";

fn linked(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.is_file() && metadata.nlink() != 1 {
            return true;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}

pub(super) fn check(home: &Path, relative: &str) -> Result<PathBuf, AccessError> {
    let target = home.join(relative);
    let root = home
        .ancestors()
        .find(|path| path.ends_with("engines"))
        .unwrap_or(home);
    for path in target.ancestors() {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if linked(&meta) || !(meta.is_file() || meta.is_dir()) => {
                return Err(AccessError::Linked {
                    path: path.to_owned(),
                });
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(AccessError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        }
        if path == root {
            break;
        }
    }
    Ok(target)
}

fn read(home: &Path, relative: &str, engine: EngineId) -> Result<Option<Secret>, AccessError> {
    let path = check(home, relative)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed());
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(AccessError::Read { path, source }),
    };
    let mut text = String::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|source| AccessError::Read { path, source })?;
    if text.len() > MAX_BYTES {
        return Err(AccessError::TooLarge { engine });
    }
    Ok(Some(Secret::new(text)))
}

fn relative(engine: EngineId) -> &'static str {
    match engine {
        EngineId::Codex => CODEX,
        EngineId::Claude | EngineId::Antigravity => API_KEY,
        EngineId::OpenCode => unreachable!("OpenCode uses its own credential service"),
    }
}

pub(super) fn load(engine: EngineId, home: &Path) -> Result<Option<Login>, AccessError> {
    read(home, relative(engine), engine)?
        .map(|raw| Login::parse(engine, raw))
        .transpose()
}

fn gemini(home: &Path, enable: bool) -> Result<(), AccessError> {
    let engine = EngineId::Antigravity;
    let mut settings = match read(home, SETTINGS, engine)? {
        Some(raw) => {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(raw.expose())
                .map_err(|source| AccessError::Decode { engine, source })?
        }
        None => serde_json::Map::new(),
    };
    match settings
        .get("modelProvider")
        .and_then(serde_json::Value::as_str)
    {
        Some("gemini") if !enable => {
            settings.remove("modelProvider");
        }
        None if enable => {
            settings.insert("modelProvider".into(), "gemini".into());
        }
        Some("gemini") | None => return Ok(()),
        Some(_) if !enable => return Ok(()),
        Some(_) => return Err(AccessError::Unsupported { engine }),
    }
    let bytes = serde_json::to_vec_pretty(&settings)
        .map_err(|source| AccessError::Encode { engine, source })?;
    artisan_paths::private::write_file(&check(home, SETTINGS)?, &bytes)?;
    Ok(())
}

pub(super) fn save(home: &Path, login: &Login) -> Result<(), AccessError> {
    let engine = login.engine();
    let path = check(home, relative(engine))?;
    if engine == EngineId::Antigravity {
        gemini(home, true)?;
    }
    artisan_paths::private::write_file(&path, login.contents().expose().as_bytes())?;
    Ok(())
}

pub(super) fn remove(home: &Path, engine: EngineId) -> Result<(), AccessError> {
    let path = check(home, relative(engine))?;
    if engine == EngineId::Antigravity {
        gemini(home, false)?;
    }
    remove_file(path)
}

pub(super) fn remove_file(path: PathBuf) -> Result<(), AccessError> {
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(AccessError::Remove { path, source }),
    }
}
