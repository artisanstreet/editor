use artisan_folders::Dialog;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSModalResponseCancel, NSModalResponseOK,
    NSOpenPanel, NSOpenSavePanelDelegate,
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

pub(super) fn choose(dialog: &Dialog) -> Result<Option<PathBuf>, PanelError> {
    let main = main_thread();
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    let boundary = match dialog {
        Dialog::Local { .. } => None,
        Dialog::Remote { root, .. } => Some(VolumeBoundary::new(root, main)?),
    };
    let (panel, response) = loop {
        let panel = NSOpenPanel::openPanel(main);
        if let Dialog::Remote { initial, .. } = dialog {
            let url = NSURL::from_directory_path(initial)
                .ok_or_else(|| PanelError::InvalidRoot(initial.clone()))?;
            panel.setDirectoryURL(Some(&url));
        }
        panel.setTreatsFilePackagesAsDirectories(true);
        panel.setCanChooseDirectories(true);
        panel.setCanChooseFiles(false);
        panel.setCanCreateDirectories(boundary.is_none());
        panel.setAllowsMultipleSelection(false);
        panel.setResolvesAliases(boundary.is_none());
        panel.setPrompt(Some(&NSString::from_str("Select Folder")));
        panel.setMessage(Some(&NSString::from_str(dialog.title())));
        app.activate();
        if let Some(delegate) = boundary.as_deref() {
            unsafe { panel.setDelegate(Some(ProtocolObject::from_ref(delegate))) };
        }
        let result = panel.runModal();
        unsafe { panel.setDelegate(None) };
        if boundary.as_ref().is_none_or(|delegate| {
            delegate.ivars().navigation.replace(Navigation::Browsing) == Navigation::Browsing
        }) {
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
    if let Some(boundary) = boundary {
        boundary.ivars().relative(&selected)?;
    }
    selected.to_file_path().map(Some).ok_or(PanelError::Empty)
}

#[cfg(test)]
#[path = "../../../tests/launch/folders/macos.rs"]
mod tests;
