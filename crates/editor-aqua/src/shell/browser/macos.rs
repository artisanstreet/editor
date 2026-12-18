use super::{Browser, Engine, SearchError, pick, search_query};
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString, NSPerformService, NSWorkspace};
use objc2_foundation::{NSBundle, NSString, NSURL};
use std::path::Path;

const SAFARI: &str = "com.apple.Safari";
const SEARCH_SERVICE: &str = "Search With %WebSearchProvider@";

fn chromium(application: &Path) -> bool {
    let Some(name) = application.file_stem() else {
        return false;
    };
    application
        .join("Contents/Frameworks")
        .join(format!("{} Framework.framework", name.to_string_lossy()))
        .is_dir()
}

fn engine(application: &Path, identifier: &str) -> Option<Engine> {
    if identifier.eq_ignore_ascii_case(SAFARI) {
        return Some(Engine::Safari);
    }
    let name = application.file_stem()?.to_string_lossy().into_owned();
    Engine::named(&name).or_else(|| chromium(application).then_some(Engine::Chromium))
}

fn browser(url: &NSURL) -> Option<Browser> {
    let program = url.to_file_path()?;
    let identifier = NSBundle::bundleWithURL(url)?
        .bundleIdentifier()?
        .to_string();
    Some(Browser {
        name: program.file_stem()?.to_string_lossy().into_owned(),
        engine: engine(&program, &identifier)?,
        program,
        arguments: Vec::new(),
        https_handler: Some(identifier),
    })
}

pub(crate) fn resolve(preferred: Option<&str>) -> Option<Browser> {
    let page = NSURL::URLWithString(&NSString::from_str("https://artisan.st"))
        .expect("invariant: the sample address is a valid URL");
    let workspace = NSWorkspace::sharedWorkspace();
    let installed = workspace
        .URLsForApplicationsToOpenURL(&page)
        .iter()
        .filter_map(|url| browser(&url))
        .collect();
    let default = workspace
        .URLForApplicationToOpenURL(&page)
        .and_then(|url| NSBundle::bundleWithURL(&url))
        .and_then(|bundle| bundle.bundleIdentifier())
        .map(|identifier| identifier.to_string());
    pick(installed, preferred, default.as_deref())
}

impl Browser {
    pub(crate) fn search(&self, text: &str) -> Result<(), SearchError> {
        if self.engine == Engine::Safari {
            return search_with_service(text);
        }
        self.start(
            std::process::Command::new("/usr/bin/open")
                .args(["-n", "-a"])
                .arg(&self.program)
                .arg("--args")
                .args(self.search_arguments(text)),
        )
    }
}

fn search_with_service(text: &str) -> Result<(), SearchError> {
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    let written = pasteboard.setString_forType(
        &NSString::from_str(&search_query(text)),
        #[expect(
            unsafe_code,
            reason = "AppKit exports the plain text type as an extern constant"
        )]
        unsafe {
            NSPasteboardTypeString
        },
    );
    let searched =
        written && NSPerformService(&NSString::from_str(SEARCH_SERVICE), Some(&pasteboard));
    if searched {
        Ok(())
    } else {
        Err(SearchError::NoSearchService)
    }
}
