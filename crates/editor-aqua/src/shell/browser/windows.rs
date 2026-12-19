use super::{Browser, Engine, pick, program_of};
use windows_registry::{CLASSES_ROOT, CURRENT_USER, Key, LOCAL_MACHINE};

const CLIENTS: &str = r"Software\Clients\StartMenuInternet";
const CHOICE: &str =
    r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice";
const NOT_FOUND: i32 = 0x8007_0002_u32.cast_signed();

fn present<T>(result: windows_registry::Result<T>, entry: &str) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) if error.code().0 == NOT_FOUND => None,
        Err(error) => {
            tracing::warn!(%error, entry, "skipped a browser registry entry it could not read");
            None
        }
    }
}

fn engine(program: &std::path::Path) -> Engine {
    let name = program
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned());
    name.as_deref()
        .and_then(Engine::named)
        .unwrap_or(Engine::Chromium)
}

fn command(key: &Key, id: &str) -> Option<std::path::PathBuf> {
    let open = present(key.open(r"shell\open\command"), id)?;
    program_of(&present(open.get_string(""), id)?)
}

fn registered(clients: &Key, id: &str) -> Option<Browser> {
    let key = present(clients.open(id), id)?;
    let capabilities = present(key.open("Capabilities"), id);
    let name = capabilities
        .as_ref()
        .and_then(|capabilities| present(capabilities.get_string("ApplicationName"), id))
        .or_else(|| present(key.get_string(""), id))
        .filter(|name| !name.trim().is_empty())?;
    let program = command(&key, id)?;
    let https_handler = capabilities
        .and_then(|capabilities| present(capabilities.open("URLAssociations"), id))
        .and_then(|associations| present(associations.get_string("https"), id));
    Some(Browser {
        name,
        engine: engine(&program),
        program,
        arguments: Vec::new(),
        https_handler,
    })
}

fn installed() -> Vec<Browser> {
    [CURRENT_USER, LOCAL_MACHINE]
        .into_iter()
        .filter_map(|root| present(root.open(CLIENTS), CLIENTS))
        .flat_map(|clients| {
            present(clients.keys(), CLIENTS)
                .into_iter()
                .flatten()
                .filter_map(|id| registered(&clients, &id))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn handler(id: &str) -> Option<Browser> {
    let key = present(CLASSES_ROOT.open(id), id)?;
    let program = command(&key, id)?;
    let name = present(key.open("Application"), id)
        .and_then(|application| present(application.get_string("ApplicationName"), id))
        .or_else(|| {
            program
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })?;
    Some(Browser {
        name,
        engine: engine(&program),
        program,
        arguments: Vec::new(),
        https_handler: Some(id.to_owned()),
    })
}

pub(crate) fn resolve(preferred: Option<&str>) -> Option<Browser> {
    let default = present(CURRENT_USER.open(CHOICE), CHOICE)
        .and_then(|choice| present(choice.get_string("ProgId"), CHOICE));
    let mut browsers = installed();
    let known = default.as_deref().is_some_and(|id| {
        browsers.iter().any(|browser| {
            browser
                .https_handler
                .as_deref()
                .is_some_and(|own| own.eq_ignore_ascii_case(id))
        })
    });
    if !known && let Some(browser) = default.as_deref().and_then(handler) {
        browsers.push(browser);
    }
    pick(browsers, preferred, default.as_deref())
}
