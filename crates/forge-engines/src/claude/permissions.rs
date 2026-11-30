mod file;

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use globset::GlobMatcher;
use serde_json::Value;

use file::{ReadFileError, read_bounded};

const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum LoadSettingsError {
    #[error("could not read the Claude Code settings file {}", file.display())]
    Unreadable {
        file: PathBuf,
        #[source]
        source: ReadFileError,
    },
    #[error("the Claude Code settings file {} is not valid JSON", file.display())]
    NotJson {
        file: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("the Claude Code settings file {} has a malformed `{field}`", file.display())]
    Malformed { file: PathBuf, field: &'static str },
}

#[derive(Debug, thiserror::Error)]
pub enum ReadRefusal {
    #[error("the Claude Code permission rule {rule} withholds it")]
    Rule { rule: String },
    #[error("a Claude Code settings file failed to load, so no file is read on the agent's behalf")]
    Unsettled(#[source] Arc<LoadSettingsError>),
}

#[derive(Debug, Clone, Default)]
pub struct Rules {
    broken: Vec<Arc<LoadSettingsError>>,
    withheld: Vec<Rule>,
}

#[derive(Debug, Clone)]
struct Rule {
    reach: Reach,
    written: String,
}

#[derive(Debug, Clone)]
enum Reach {
    Everything,
    Paths {
        bases: Vec<PathBuf>,
        glob: GlobMatcher,
    },
}

struct Anchors<'a> {
    user_home: &'a Path,
    root: &'a Path,
    cwd: &'a Path,
}

impl Rules {
    #[must_use]
    pub fn load(home: &Path, cwd: &Path) -> Self {
        let mut project: Vec<_> = cwd.ancestors().take_while(|dir| *dir != home).collect();
        if let Some(root) = project.iter().position(|dir| dir.join(".git").exists()) {
            project.truncate(root + 1);
        } else {
            project.truncate(1);
        }
        let root = project
            .last()
            .map_or_else(|| cwd.to_path_buf(), |dir| dir.to_path_buf());
        let user_home = std::env::home_dir().unwrap_or_else(|| home.to_path_buf());
        let mut files = vec![(home.join(".claude").join("settings.json"), root)];
        for dir in project.into_iter().rev() {
            files.push((dir.join(".claude").join("settings.json"), dir.to_path_buf()));
            files.push((
                dir.join(".claude").join("settings.local.json"),
                dir.to_path_buf(),
            ));
        }
        let mut rules = Self::default();
        for (file, root) in files {
            let anchors = Anchors {
                user_home: &user_home,
                root: &root,
                cwd,
            };
            if let Err(error) = rules.read_file(&file, &anchors) {
                let logged: &dyn std::error::Error = &error;
                tracing::warn!(
                    error = logged,
                    "a Claude Code settings file failed to load; reads are refused until it is repaired"
                );
                rules.broken.push(Arc::new(error));
            }
        }
        rules
    }

    fn read_file(&mut self, path: &Path, anchors: &Anchors<'_>) -> Result<(), LoadSettingsError> {
        let bytes = match read_bounded(path, MAX_SETTINGS_BYTES) {
            Ok(bytes) => bytes,
            Err(ReadFileError::Open { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                return Ok(());
            }
            Err(source) => {
                return Err(LoadSettingsError::Unreadable {
                    file: path.to_path_buf(),
                    source,
                });
            }
        };
        let value = serde_json::from_slice::<Value>(&bytes).map_err(|source| {
            LoadSettingsError::NotJson {
                file: path.to_path_buf(),
                source,
            }
        })?;
        let malformed = |field| LoadSettingsError::Malformed {
            file: path.to_path_buf(),
            field,
        };
        let settings = value.as_object().ok_or_else(|| malformed("settings"))?;
        let Some(permissions) = settings.get("permissions") else {
            return Ok(());
        };
        let permissions = permissions
            .as_object()
            .ok_or_else(|| malformed("permissions"))?;
        if permissions
            .get("defaultMode")
            .is_some_and(|mode| !mode.is_string())
        {
            return Err(malformed("permissions.defaultMode"));
        }
        rule_texts(permissions.get("allow")).ok_or_else(|| malformed("permissions.allow"))?;
        let ask = rule_texts(permissions.get("ask")).ok_or_else(|| malformed("permissions.ask"))?;
        let deny =
            rule_texts(permissions.get("deny")).ok_or_else(|| malformed("permissions.deny"))?;
        self.withheld.extend(
            ask.into_iter()
                .chain(deny)
                .filter_map(|rule| read_rule(rule, anchors, path)),
        );
        Ok(())
    }

    pub fn may_read(&self, path: &Path) -> Result<(), ReadRefusal> {
        if let Some(broken) = self.broken.first() {
            return Err(ReadRefusal::Unsettled(Arc::clone(broken)));
        }
        let forms = forms(path);
        match self
            .withheld
            .iter()
            .find(|rule| forms.iter().any(|path| rule.covers(path)))
        {
            Some(rule) => Err(ReadRefusal::Rule {
                rule: rule.written.clone(),
            }),
            None => Ok(()),
        }
    }
}

impl Rule {
    fn covers(&self, path: &Path) -> bool {
        match &self.reach {
            Reach::Everything => true,
            Reach::Paths { bases, glob } => bases.iter().any(|base| {
                path.strip_prefix(base).is_ok_and(|rest| {
                    let parts: Vec<String> = rest
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy().into_owned())
                        .collect();
                    (1..=parts.len()).any(|end| glob.is_match(parts[..end].join("/")))
                })
            }),
        }
    }
}

fn rule_texts(list: Option<&Value>) -> Option<Vec<&str>> {
    match list {
        None => Some(Vec::new()),
        Some(list) => list.as_array()?.iter().map(Value::as_str).collect(),
    }
}

fn read_rule(text: &str, anchors: &Anchors<'_>, file: &Path) -> Option<Rule> {
    let text = text.trim();
    let (tool, spec) = match text.split_once('(') {
        Some((tool, rest)) => (tool.trim(), Some(rest.strip_suffix(')').map(str::trim))),
        None => (text, None),
    };
    if tool != "Read" {
        return None;
    }
    let reach = match spec {
        None => Reach::Everything,
        Some(spec) => spec
            .and_then(|spec| path_reach(spec, anchors))
            .unwrap_or_else(|| {
                tracing::warn!(
                    rule = text,
                    file = %file.display(),
                    "a Claude Code Read rule Forge cannot parse withholds every file"
                );
                Reach::Everything
            }),
    };
    Some(Rule {
        reach,
        written: text.to_owned(),
    })
}

fn path_reach(spec: &str, anchors: &Anchors<'_>) -> Option<Reach> {
    let (base, pattern, anchored) = spec.strip_prefix("//").map_or_else(
        || {
            if spec == "~" {
                (anchors.user_home.to_path_buf(), "**", true)
            } else if let Some(rest) = spec.strip_prefix("~/") {
                (anchors.user_home.to_path_buf(), rest, true)
            } else if let Some(rest) = spec.strip_prefix('/') {
                (anchors.root.to_path_buf(), rest, true)
            } else if let Some(rest) = spec.strip_prefix("./") {
                (anchors.cwd.to_path_buf(), rest, true)
            } else {
                let anchored = spec.trim_end_matches('/').contains('/');
                (anchors.cwd.to_path_buf(), spec, anchored)
            }
        },
        absolute,
    );
    let pattern = pattern.trim_end_matches('/');
    let pattern = match (pattern.is_empty(), anchored) {
        (true, _) => "**".to_owned(),
        (false, true) => pattern.to_owned(),
        (false, false) => format!("**/{pattern}"),
    };
    let glob = globset::GlobBuilder::new(&pattern)
        .literal_separator(true)
        .case_insensitive(cfg!(windows))
        .build()
        .ok()?
        .compile_matcher();
    Some(Reach::Paths {
        bases: forms(&base),
        glob,
    })
}

fn absolute(rest: &str) -> (PathBuf, &str, bool) {
    if cfg!(windows) {
        let mut chars = rest.chars();
        if let (Some(drive), Some('/')) = (chars.next(), chars.next())
            && drive.is_ascii_alphabetic()
        {
            return (
                PathBuf::from(format!("{drive}:\\")),
                rest.split_at(2).1,
                true,
            );
        }
    }
    (PathBuf::from("/"), rest, true)
}

fn forms(path: &Path) -> Vec<PathBuf> {
    let lexical = normalize(path);
    let real = path
        .ancestors()
        .find_map(|ancestor| {
            let real = std::fs::canonicalize(ancestor).ok()?;
            let rest = path.strip_prefix(ancestor).ok()?;
            Some(normalize(&real.join(rest)))
        })
        .unwrap_or_else(|| lexical.clone());
    if real == lexical {
        vec![lexical]
    } else {
        vec![lexical, real]
    }
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !out.has_root() {
                    out.push("..");
                }
            }
            other @ (Component::Prefix(_) | Component::RootDir | Component::Normal(_)) => {
                out.push(other);
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "../../tests/claude/permissions/unit.rs"]
mod tests;
