use std::path::PathBuf;

#[cfg(any(target_os = "linux", feature = "test-support"))]
pub mod desktop_entry;
#[cfg(target_os = "linux")]
#[path = "browser/linux.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "browser/macos.rs"]
mod native;
#[cfg(windows)]
#[path = "browser/windows.rs"]
mod native;
mod page;

#[cfg(not(target_os = "ios"))]
use native::candidates;
use page::{search_page, search_query};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Chromium,
    Gecko,
    Safari,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Browser {
    pub name: String,
    pub engine: Engine,
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub https_handler: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("start {}", program.display())]
    Start {
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[cfg(target_os = "macos")]
    #[error("macOS has no web search service to open Safari with")]
    NoSearchService,
}

const GECKO: [&str; 6] = [
    "firefox",
    "librewolf",
    "waterfox",
    "zen",
    "floorp",
    "mullvadbrowser",
];
const CHROMIUM: [&str; 10] = [
    "brave", "chrome", "chromium", "edge", "helium", "msedge", "opera", "thorium", "vivaldi",
    "yandex",
];

impl Engine {
    #[must_use]
    pub fn named(program: &str) -> Option<Self> {
        let program = program.to_ascii_lowercase();
        let mut words = program.split(|letter: char| !letter.is_ascii_alphanumeric());
        words.find_map(|word| {
            if GECKO.contains(&word) {
                Some(Self::Gecko)
            } else if CHROMIUM.contains(&word) {
                Some(Self::Chromium)
            } else {
                None
            }
        })
    }
}

#[must_use]
pub fn program_of(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let program = if let Some(rest) = command.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        let lower = command.to_ascii_lowercase();
        let end = lower.find(".exe").map_or(command.len(), |at| at + 4);
        command
            .get(..end)
            .expect("invariant: ASCII lowercasing keeps the .exe offset on a char boundary")
    };
    (!program.trim().is_empty()).then(|| PathBuf::from(program.trim()))
}

#[must_use]
pub fn pick(
    installed: Vec<Browser>,
    preferred: Option<&str>,
    default_handler: Option<&str>,
) -> Option<Browser> {
    let named = preferred.and_then(|name| {
        installed
            .iter()
            .position(|browser| browser.name.eq_ignore_ascii_case(name.trim()))
    });
    let default = default_handler.and_then(|handler| {
        installed.iter().position(|browser| {
            browser
                .https_handler
                .as_deref()
                .is_some_and(|own| own.eq_ignore_ascii_case(handler))
        })
    });
    let index = named
        .or(default)
        .or_else(|| (!installed.is_empty()).then_some(0))?;
    installed.into_iter().nth(index)
}

impl Browser {
    #[must_use]
    pub fn search_arguments(&self, text: &str) -> Vec<String> {
        let search = match self.engine {
            Engine::Chromium => vec![format!("? {}", search_query(text))],
            Engine::Gecko => vec!["-search".to_owned(), search_query(text)],
            Engine::Safari | Engine::Other => vec![search_page(text)],
        };
        self.arguments.iter().cloned().chain(search).collect()
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn search(&self, text: &str) -> Result<(), SearchError> {
        self.start(std::process::Command::new(&self.program).args(self.search_arguments(text)))
    }

    fn start(&self, command: &mut std::process::Command) -> Result<(), SearchError> {
        let failed = |source| SearchError::Start {
            program: self.program.clone(),
            source,
        };
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            command.process_group(0);
        }
        let mut started = command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(failed)?;
        let program = self.program.clone();
        std::thread::Builder::new()
            .name("browser-search".into())
            .spawn(move || match started.wait() {
                Ok(status) if status.success() => {}
                Ok(status) => {
                    tracing::warn!(program = %program.display(), %status, "the browser search ended with a failure");
                }
                Err(error) => {
                    tracing::warn!(program = %program.display(), %error, "could not follow the browser search");
                }
            })
            .map(drop)
            .map_err(failed)
    }
}

#[cfg(target_os = "ios")]
fn candidates() -> (Vec<Browser>, Option<String>) {
    (Vec::new(), None)
}

fn resolve(preferred: Option<&str>) -> Option<Browser> {
    let (installed, default) = candidates();
    pick(installed, preferred, default.as_deref())
}

#[must_use]
pub fn names(installed: &[Browser]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for browser in installed {
        let name = browser.name.trim();
        if !name.is_empty() && !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
            names.push(name.to_owned());
        }
    }
    names.sort_by_key(|name| name.to_lowercase());
    names
}

pub(crate) fn list() -> std::io::Result<std::sync::mpsc::Receiver<Vec<String>>> {
    let (listed, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("browser-list".into())
        .spawn(move || {
            if listed.send(names(&candidates().0)).is_err() {
                tracing::debug!("the browser list finished after its settings moved on");
            }
        })?;
    Ok(receiver)
}

pub(crate) type Found = (Option<Browser>, Option<aqua::prelude::FileIcon>);

pub(crate) fn look_up(
    preferred: Option<String>,
) -> std::io::Result<std::sync::mpsc::Receiver<Found>> {
    let (found, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("browser-lookup".into())
        .spawn(move || {
            let browser = resolve(preferred.as_deref());
            let icon = browser
                .as_ref()
                .and_then(|browser| aqua::prelude::file_icon(&browser.program, 32));
            if found.send((browser, icon)).is_err() {
                tracing::debug!("the browser lookup finished after its menu moved on");
            }
        })?;
    Ok(receiver)
}
