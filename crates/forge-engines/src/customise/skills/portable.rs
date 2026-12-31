use super::{backups_root, entries, move_folder, replacing, skill_metadata};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableFile {
    pub content: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub executable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PortableSkill(BTreeMap<String, PortableFile>);

#[derive(Debug, thiserror::Error)]
pub enum PackSkillError {
    #[error("read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} has a file name that isn't Unicode", path.display())]
    FileName { path: PathBuf },
    #[error("the skill's folder is called {folder}, but its SKILL.md doesn't use that name")]
    Renamed { folder: String },
}

#[derive(Debug, thiserror::Error)]
pub enum UnpackSkillError {
    #[error("the skill has a file outside its folder: {path}")]
    UnsafePath { path: String },
    #[error("the shared skill {name} names itself something else")]
    Renamed { name: String },
    #[error("decode {path}")]
    Decode {
        path: String,
        #[source]
        source: base64::DecodeError,
    },
    #[error("write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[derive(Debug)]
pub struct PackedSkills(pub BTreeMap<String, Result<PortableSkill, PackSkillError>>);

#[cfg(unix)]
fn executable(metadata: &fs::Metadata, _bytes: &[u8]) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_metadata: &fs::Metadata, bytes: &[u8]) -> bool {
    bytes.starts_with(b"#!")
}

fn relative(path: &Path) -> Option<String> {
    path.components()
        .map(|component| match component {
            Component::Normal(part) => part.to_str(),
            Component::Prefix(_)
            | Component::RootDir
            | Component::CurDir
            | Component::ParentDir => None,
        })
        .collect::<Option<Vec<_>>>()
        .map(|parts| parts.join("/"))
}

fn declares_name(bytes: &[u8], name: &str) -> bool {
    skill_metadata(&String::from_utf8_lossy(bytes)).is_some_and(|(named, _)| named == name)
}

fn pack(folder: &Path, name: &str) -> Result<PortableSkill, PackSkillError> {
    let unreadable = |path: &Path| {
        let path = path.to_owned();
        move |source| PackSkillError::Read { path, source }
    };
    let mut files = BTreeMap::new();
    let mut named = false;
    for entry in entries(folder).map_err(unreadable(folder))? {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let inside = path
            .strip_prefix(folder)
            .expect("invariant: a walked file is inside the walked folder");
        let relative = relative(inside).ok_or_else(|| PackSkillError::FileName {
            path: path.to_owned(),
        })?;
        let bytes = fs::read(path).map_err(unreadable(path))?;
        let metadata = fs::metadata(path).map_err(unreadable(path))?;
        let executable = executable(&metadata, &bytes);
        if relative == "SKILL.md" {
            named = declares_name(&bytes, name);
        }
        let content = BASE64.encode(bytes);
        files.insert(
            relative,
            PortableFile {
                content,
                executable,
            },
        );
    }
    if named {
        Ok(PortableSkill(files))
    } else {
        Err(PackSkillError::Renamed {
            folder: name.to_owned(),
        })
    }
}

pub fn pack_skills(skills_dir: &Path) -> Result<PackedSkills, PackSkillError> {
    let unreadable = |source| PackSkillError::Read {
        path: skills_dir.to_owned(),
        source,
    };
    let folders = match fs::read_dir(skills_dir) {
        Ok(folders) => folders,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(PackedSkills(BTreeMap::new()));
        }
        Err(source) => return Err(unreadable(source)),
    };
    let _replacing = replacing();
    let mut skills = BTreeMap::new();
    for folder in folders {
        let path = folder.map_err(unreadable)?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return Err(PackSkillError::FileName { path });
        };
        if name.starts_with('.') || !path.join("SKILL.md").is_file() {
            continue;
        }
        skills.insert(name.to_owned(), pack(&path, name));
    }
    Ok(PackedSkills(skills))
}

impl From<PortableSkill> for serde_json::Value {
    fn from(skill: PortableSkill) -> Self {
        let mut files = serde_json::Map::with_capacity(skill.0.len());
        for (
            path,
            PortableFile {
                content,
                executable,
            },
        ) in skill.0
        {
            let mut fields = serde_json::Map::with_capacity(1 + usize::from(executable));
            fields.insert("content".to_owned(), Self::String(content));
            if executable {
                fields.insert("executable".to_owned(), Self::Bool(true));
            }
            files.insert(path, Self::Object(fields));
        }
        Self::Object(files)
    }
}

impl PortableSkill {
    fn named(&self, name: &str) -> bool {
        self.0
            .get("SKILL.md")
            .is_some_and(|file| match BASE64.decode(&file.content) {
                Ok(bytes) => declares_name(&bytes, name),
                Err(error) => {
                    tracing::warn!(skill = name, %error, "a shared SKILL.md isn't valid base64");
                    false
                }
            })
    }

    pub fn unpack(&self, name: &str, folder: &Path) -> Result<(), UnpackSkillError> {
        if !self.named(name) {
            return Err(UnpackSkillError::Renamed {
                name: name.to_owned(),
            });
        }
        for (inside, file) in &self.0 {
            if inside.contains('\\') || relative(Path::new(inside)).as_ref() != Some(inside) {
                return Err(UnpackSkillError::UnsafePath {
                    path: inside.clone(),
                });
            }
            let bytes =
                BASE64
                    .decode(&file.content)
                    .map_err(|source| UnpackSkillError::Decode {
                        path: inside.clone(),
                        source,
                    })?;
            let path = folder.join(inside);
            write(&path, &bytes, file.executable)
                .map_err(|source| UnpackSkillError::Write { path, source })?;
        }
        Ok(())
    }
}

fn write(path: &Path, bytes: &[u8], executable: bool) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    tracing::trace!(executable, "Windows keeps no executable flag");
    Ok(())
}

#[derive(Debug, thiserror::Error)]
#[error("move the skill {name} to the backups")]
pub struct RetireSkillError {
    pub name: String,
    #[source]
    pub source: io::Error,
}

pub fn retire_skill(skills_dir: &Path, name: &str) -> Result<(), RetireSkillError> {
    let _replacing = replacing();
    let folder = skills_dir.join(name);
    let backup = backups_root(skills_dir).join(format!("{name}-{}", artisan_api::now()));
    match move_folder(&folder, &backup) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(RetireSkillError {
            name: name.to_owned(),
            source,
        }),
    }
}

#[cfg(all(test, unix))]
#[path = "../../../tests/customise/skills/portable.rs"]
mod tests;
