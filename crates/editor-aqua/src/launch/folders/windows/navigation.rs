use super::local_path;
use artisan_folders::{DialogEvent, FolderUpdate, Listing};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    io::{self, Write},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
};
use windows::Win32::{
    Foundation::{E_FAIL, HWND, LPARAM, LRESULT, S_FALSE, WPARAM},
    System::Ole::IOleWindow,
    UI::{
        Shell::{
            DefSubclassProc, IFileDialog, IShellItem, RemoveWindowSubclass,
            SHCreateItemFromParsingName, SetWindowSubclass,
        },
        WindowsAndMessaging::{PostMessageW, WM_APP},
    },
};
use windows_core::{HSTRING, Interface, Result};

const LISTED: u32 = WM_APP + 1;

pub(super) type Requests = Weak<Sender<DialogEvent>>;

pub(super) struct Navigation {
    window: HWND,
    requests: Requests,
    view: Rc<View>,
}

enum Visit {
    Idle,
    Opening { sequence: u64, path: PathBuf },
    Failed(PathBuf),
}

enum Action {
    Ignore,
    Title(String),
    Enter(PathBuf),
}

fn name(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .expect("invariant: a requested directory is below the projection root")
        .to_string_lossy()
}

impl Visit {
    fn update(&mut self, update: FolderUpdate, computer: &str) -> Action {
        let path = match self {
            Self::Opening { sequence, path } if *sequence == update.sequence => path,
            Self::Idle | Self::Opening { .. } | Self::Failed(_) => return Action::Ignore,
        };
        let error = match update.listing {
            Listing::Waiting => {
                return Action::Title(format!(
                    "Waiting for {}. Check {computer} for a permission request.",
                    name(path)
                ));
            }
            Listing::Ready => {
                let path = path.clone();
                *self = Self::Idle;
                return Action::Enter(path);
            }
            Listing::Declined(reason) => reason.to_string(),
            Listing::Timeout => {
                format!("{computer} didn’t respond. Check for a permission request and try again.")
            }
            Listing::Network => {
                format!("Couldn’t reach {computer}. Open the folder again when it’s connected.")
            }
        };
        *self = Self::Failed(path.clone());
        Action::Title(error)
    }

    fn selectable(&self, path: &Path) -> bool {
        match self {
            Self::Idle => true,
            Self::Failed(folder) | Self::Opening { path: folder, .. } => folder != path,
        }
    }
}

struct View {
    dialog: IFileDialog,
    title: HSTRING,
    computer: String,
    updates: Receiver<FolderUpdate>,
    ready: RefCell<HashSet<PathBuf>>,
    visit: RefCell<Visit>,
    sequence: Cell<u64>,
}

impl View {
    fn status(&self, text: &str) -> Result<()> {
        unsafe { self.dialog.SetTitle(&HSTRING::from(text)) }
    }

    fn restore_title(&self) -> Result<()> {
        unsafe { self.dialog.SetTitle(&self.title) }
    }

    fn update(&self) -> Result<()> {
        loop {
            let update = match self.updates.try_recv() {
                Ok(update) => update,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => return Err(E_FAIL.into()),
            };
            let action = self.visit.borrow_mut().update(update, &self.computer);
            match action {
                Action::Ignore => {}
                Action::Title(text) => self.status(&text)?,
                Action::Enter(path) => {
                    self.ready.borrow_mut().insert(path.clone());
                    self.restore_title()?;
                    unsafe {
                        let item: IShellItem =
                            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
                        self.dialog.SetFolder(&item)?;
                    }
                }
            }
        }
    }
}

unsafe extern "system" fn message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    if message == LISTED {
        let view = unsafe { &*(data as *const View) };
        if let Err(error) = view.update() {
            tracing::warn!(%error, "Cannot refresh the project dialog");
            if let Err(close) = unsafe { view.dialog.Close(error.code()) } {
                tracing::warn!(%close, "Cannot close the project dialog");
            }
        }
        return LRESULT(0);
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

fn notify(window: usize) -> Result<()> {
    unsafe { PostMessageW(Some(HWND(window as *mut _)), LISTED, WPARAM(0), LPARAM(0)) }
}

fn read(window: usize, updates: Sender<FolderUpdate>) {
    let replies =
        serde_json::Deserializer::from_reader(io::stdin().lock()).into_iter::<FolderUpdate>();
    for reply in replies {
        let update = match reply {
            Ok(update) => update,
            Err(error) => {
                tracing::warn!(%error, "Cannot read the project listing");
                break;
            }
        };
        if updates.send(update).is_err() {
            return;
        }
        if let Err(error) = notify(window) {
            tracing::warn!(%error, "Cannot notify the project dialog");
            return;
        }
    }
    drop(updates);
    if let Err(error) = notify(window) {
        tracing::debug!(%error, "Project dialog already closed");
    }
}

pub(super) fn with_requests(show: impl FnOnce(Requests) -> Result<()>) -> Result<()> {
    let (requests, events) = mpsc::channel();
    let writer = thread::Builder::new()
        .name("project-requests".into())
        .spawn(move || -> Result<()> {
            let mut output = io::stdout().lock();
            for event in events {
                serde_json::to_writer(&mut output, &event)
                    .map_err(|error| windows_core::Error::new(E_FAIL, error.to_string()))?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
            Ok(())
        })?;
    let requests = Rc::new(requests);
    let result = show(Rc::downgrade(&requests));
    drop(requests);
    writer
        .join()
        .expect("invariant: the folder request writer returns all errors")?;
    result
}

impl Navigation {
    pub(super) fn start(
        dialog: &IFileDialog,
        root: &Path,
        title: HSTRING,
        requests: Requests,
    ) -> Result<Self> {
        let window = unsafe { dialog.cast::<IOleWindow>()?.GetWindow()? };
        let (send, updates) = mpsc::channel();
        let current = local_path(&unsafe { dialog.GetFolder()? })?;
        let ready = current
            .ancestors()
            .take_while(|path| path.starts_with(root))
            .map(Path::to_owned)
            .collect();
        let computer = root
            .file_name()
            .expect("invariant: projected root has a computer name")
            .to_string_lossy()
            .into_owned();
        let view = Rc::new(View {
            dialog: dialog.clone(),
            title,
            computer,
            updates,
            ready: RefCell::new(ready),
            visit: RefCell::new(Visit::Idle),
            sequence: Cell::new(0),
        });
        let handle = window.0 as usize;
        thread::Builder::new()
            .name("project-folders".into())
            .spawn(move || read(handle, send))?;
        unsafe {
            SetWindowSubclass(window, Some(message), 1, Rc::as_ptr(&view) as usize).ok()?;
        }
        Ok(Self {
            window,
            requests,
            view,
        })
    }

    fn send(&self, event: DialogEvent) -> Result<()> {
        self.requests
            .upgrade()
            .ok_or(E_FAIL)?
            .send(event)
            .map_err(|error| windows_core::Error::new(E_FAIL, error.to_string()))
    }

    pub(super) fn selectable(&self, path: &Path) -> bool {
        self.view.visit.borrow().selectable(path)
    }

    pub(super) fn abandon(&self) -> Result<()> {
        match &*self.view.visit.borrow() {
            Visit::Idle => return Ok(()),
            Visit::Opening { .. } => self.send(DialogEvent::Abandon)?,
            Visit::Failed(_) => {}
        }
        self.view.visit.replace(Visit::Idle);
        self.view.restore_title()
    }

    pub(super) fn visit(&self, path: PathBuf) -> Result<()> {
        if self.view.ready.borrow().contains(&path) {
            return self.abandon();
        }
        if matches!(&*self.view.visit.borrow(), Visit::Opening { path: current, .. } if current == &path)
        {
            return Err(S_FALSE.into());
        }
        let sequence = self.view.sequence.get() + 1;
        self.view.sequence.set(sequence);
        self.view.status(&format!(
            "Opening {} on {}…",
            name(&path),
            self.view.computer
        ))?;
        self.send(DialogEvent::Visit {
            sequence,
            path: path.clone(),
        })?;
        self.view.visit.replace(Visit::Opening { sequence, path });
        Err(S_FALSE.into())
    }
}

impl Drop for Navigation {
    fn drop(&mut self) {
        unsafe {
            if !RemoveWindowSubclass(self.window, Some(message), 1).as_bool() {
                tracing::debug!("Project dialog window already closed");
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/launch/folders/windows/navigation.rs"]
mod tests;
