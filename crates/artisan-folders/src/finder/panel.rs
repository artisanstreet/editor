use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSAlert, NSApplication, NSApplicationActivationPolicy, NSModalResponseCancel,
    NSModalResponseOK, NSOpenPanel, NSOpenSavePanelDelegate, NSTextField,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, NSURL};
use std::cell::Cell;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, PartialEq)]
enum Navigation {
    Browsing,
    ReturnToRoot,
}

struct Volume {
    path: PathBuf,
    url: Retained<NSURL>,
    navigation: Cell<Navigation>,
}

impl Volume {
    fn new(root: &Path) -> Result<Self, PanelError> {
        let url = NSURL::from_directory_path(root)
            .ok_or_else(|| PanelError::InvalidRoot(root.to_owned()))?;
        let path = url
            .to_file_path()
            .ok_or_else(|| PanelError::InvalidRoot(root.to_owned()))?;
        Ok(Self {
            path,
            url,
            navigation: Cell::new(Navigation::Browsing),
        })
    }

    fn relative(&self, url: &NSURL) -> Result<PathBuf, PanelError> {
        if !url.isFileURL() {
            return Err(PanelError::Empty);
        }
        let path = url.to_file_path().ok_or(PanelError::Empty)?;
        match path.strip_prefix(&self.path) {
            Ok(suffix)
                if suffix
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))) =>
            {
                Ok(suffix.to_owned())
            }
            Ok(_) | Err(_) => Err(PanelError::Outside(path)),
        }
    }
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Volume]
    struct VolumeBoundary;

    unsafe impl NSObjectProtocol for VolumeBoundary {}

    unsafe impl NSOpenSavePanelDelegate for VolumeBoundary {
        #[unsafe(method(panel:shouldEnableURL:))]
        fn enable(&self, _sender: &AnyObject, url: &NSURL) -> bool {
            self.ivars().relative(url).is_ok()
        }

        #[unsafe(method(panel:didChangeToDirectoryURL:))]
        fn navigate(&self, sender: &AnyObject, url: Option<&NSURL>) {
            if url.is_none_or(|current| self.ivars().relative(current).is_err()) {
                let panel = sender
                    .downcast_ref::<NSOpenPanel>()
                    .expect("invariant: the boundary is attached to the project panel");
                self.ivars().navigation.set(Navigation::ReturnToRoot);
                unsafe { panel.cancel(None) };
            }
        }
    }
);

impl VolumeBoundary {
    fn new(root: &Path, main: MainThreadMarker) -> Result<Retained<Self>, PanelError> {
        let this = Self::alloc(main).set_ivars(Volume::new(root)?);
        Ok(unsafe { msg_send![super(this), init] })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PanelError {
    #[error("cannot represent the projected volume {} as a file URL",.0.display())]
    InvalidRoot(PathBuf),
    #[error("the folder panel could not present (response {0})")]
    Response(isize),
    #[error("the folder panel returned no location")]
    Empty,
    #[error("the folder {} is outside the projected volume",.0.display())]
    Outside(PathBuf),
}

fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new()
        .expect("invariant: Finder selection runs on the application main thread")
}

pub(super) fn choose(root: &Path) -> Result<Option<Vec<String>>, PanelError> {
    let main = main_thread();
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    let boundary = VolumeBoundary::new(root, main)?;
    let (panel, response) = loop {
        let panel = NSOpenPanel::openPanel(main);
        panel.setDirectoryURL(Some(&boundary.ivars().url));
        panel.setTreatsFilePackagesAsDirectories(true);
        panel.setCanChooseDirectories(true);
        panel.setCanChooseFiles(false);
        panel.setCanCreateDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setResolvesAliases(false);
        panel.setPrompt(Some(&NSString::from_str("Select Folder")));
        let name = root
            .file_name()
            .expect("invariant: the projection has a volume name")
            .to_string_lossy();
        panel.setMessage(Some(&NSString::from_str(&format!(
            "Choose a project on {name}"
        ))));
        app.activate();
        unsafe { panel.setDelegate(Some(ProtocolObject::from_ref(&*boundary))) };
        let result = panel.runModal();
        unsafe { panel.setDelegate(None) };
        if boundary.ivars().navigation.replace(Navigation::Browsing) == Navigation::Browsing {
            break (panel, result);
        }
    };
    if response == NSModalResponseCancel {
        return Ok(None);
    }
    if response != NSModalResponseOK {
        return Err(PanelError::Response(response));
    }
    let selected = panel.URL().ok_or(PanelError::Empty)?;
    let subpath = boundary.ivars().relative(&selected)?;
    Ok(Some(
        subpath
            .iter()
            .map(|name| name.to_string_lossy().into_owned())
            .collect(),
    ))
}

pub(super) fn show_selection(path: &str) {
    let alert = NSAlert::new(main_thread());
    alert.setMessageText(&NSString::from_str("Selected project"));
    let location = NSTextField::wrappingLabelWithString(&NSString::from_str(path), main_thread());
    location.setPreferredMaxLayoutWidth(560.0);
    location.sizeToFit();
    alert.setAccessoryView(Some(&location));
    alert.runModal();
}

#[cfg(test)]
#[path = "../../tests/finder/panel.rs"]
mod tests;
