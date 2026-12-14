mod browser;
mod cloud;
#[expect(
    trivial_casts,
    clippy::inline_always,
    clippy::ref_as_ptr,
    reason = "windows-core generates the COM vtable and conversion implementations"
)]
mod dialog;
mod directory;
use crate::transport;

pub use browser::disconnect;

use crate::{Folder, FolderId};
use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use transport::{Client, ExchangeError};
use windows::core::HSTRING;

#[derive(Debug)]
enum View {
    Mount,
    Pick,
    Browse(std::os::windows::io::OwnedHandle),
}

#[derive(Debug, thiserror::Error)]
pub enum PreviewError {
    #[error("the projection needs a new absolute directory, got {}", .0.display())]
    Root(PathBuf),
    #[error("open {} in Explorer (shell error {code})", path.display())]
    Open { path: PathBuf, code: usize },
    #[error("create disconnect signal for {}", path.display())]
    CreateSignal {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("wait for disconnect of {}", path.display())]
    WaitSignal {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("find preview to disconnect at {}", path.display())]
    FindSignal {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("signal disconnect at {}", path.display())]
    Signal {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("create projection at {}", path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("inspect preview directory {}", path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("refusing to remove replaced directory {}", .0.display())]
    Replaced(PathBuf),
    #[error("remove temporary directory {}", path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("register projection at {}", path.display())]
    Register {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("connect projection at {}", path.display())]
    Connect {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("populate projection at {}", path.display())]
    Populate {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("disconnect projection at {}", path.display())]
    Disconnect {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("unregister projection at {}", path.display())]
    Unregister {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("show the folder dialog for {}", path.display())]
    Dialog {
        path: PathBuf,
        #[source]
        source: windows::core::Error,
    },
    #[error("selection {} is not a projected folder", .0.display())]
    Outside(PathBuf),
    #[error(transparent)]
    Transport(#[from] transport::ConnectError),
    #[error(transparent)]
    Exchange(#[from] ExchangeError),
    #[error("locate the folder picker executable")]
    Executable(#[source] io::Error),
    #[error("launch the folder picker")]
    Launch(#[source] io::Error),
    #[error("folder picker exited with {0}")]
    Exit(std::process::ExitStatus),
    #[error("decode folder selection")]
    ReadChoice(#[source] serde_json::Error),
    #[error("write folder selection")]
    WriteChoice(#[source] serde_json::Error),
    #[error("wait for preview dismissal")]
    Input(#[source] io::Error),
    #[error("write preview output")]
    Output(#[source] io::Error),
    #[error("stop folder transport")]
    Stop(#[source] io::Error),
    #[error("wait for folder transport")]
    Wait(#[source] io::Error),
}

#[derive(Debug)]
struct Session {
    client: Client,
    paths: Mutex<HashMap<FolderId, PathBuf>>,
    opened: Mutex<BTreeMap<PathBuf, i64>>,
}

fn report(message: fmt::Arguments<'_>) {
    if let Err(error) = writeln!(io::stderr(), "{message}") {
        let diagnostic =
            HSTRING::from(format!("projection diagnostics failed: {error}: {message}"));
        unsafe {
            windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(&diagnostic);
        }
    }
}

impl Session {
    fn children(&self, folder: FolderId, file: i64) -> Result<Vec<Folder>, ExchangeError> {
        let folders = self.client.list(folder)?;
        let parent = self.record(folder, &folders)?;
        self.opened
            .lock()
            .expect("invariant: open directories are recorded")
            .insert(parent, file);
        Ok(folders)
    }

    fn record(&self, folder: FolderId, folders: &[Folder]) -> Result<PathBuf, ExchangeError> {
        let mut paths = self
            .paths
            .lock()
            .expect("invariant: folder path map is intact");
        let parent = paths
            .get(&folder)
            .ok_or(ExchangeError::Unknown(folder))?
            .clone();
        for child in folders {
            let path = parent.join(&child.name);
            if paths.get(&child.id).is_some_and(|known| known != &path) {
                return Err(ExchangeError::Conflict(child.id));
            }
        }
        for child in folders {
            paths.insert(child.id, parent.join(&child.name));
        }
        Ok(parent)
    }

    fn view(&self, root: &Path, view: &View) -> Result<(), PreviewError> {
        match view {
            View::Browse(signal) => return browser::wait(root, signal),
            View::Pick => {}
            View::Mount => {
                writeln!(
                    io::stdout(),
                    "Browsing {}. Press Enter to disconnect.",
                    root.display()
                )
                .map_err(PreviewError::Output)?;
                io::stdin()
                    .read_line(&mut String::new())
                    .map_err(PreviewError::Input)?;
                return Ok(());
            }
        }
        let exe = std::env::current_exe().map_err(PreviewError::Executable)?;
        let output = std::process::Command::new(exe)
            .arg("dialog")
            .arg(root)
            .stderr(std::process::Stdio::inherit())
            .output()
            .map_err(PreviewError::Launch)?;
        if !output.status.success() {
            return Err(PreviewError::Exit(output.status));
        }
        if let Some(selected) = serde_json::from_slice::<Option<PathBuf>>(&output.stdout)
            .map_err(PreviewError::ReadChoice)?
        {
            let id = self
                .paths
                .lock()
                .expect("invariant: folder path map is intact")
                .iter()
                .find_map(|(&id, path)| (path == &selected).then_some(id))
                .ok_or(PreviewError::Outside(selected))?;
            let remote = self.client.resolve(id)?;
            writeln!(io::stdout(), "{remote}").map_err(PreviewError::Output)?;
        }
        Ok(())
    }

    fn project(
        self: &Arc<Self>,
        root: &Path,
        path: &HSTRING,
        visit: impl FnOnce(&Self) -> Result<(), PreviewError>,
        children: &[Folder],
    ) -> Result<(), PreviewError> {
        let key =
            cloud::connect(path, Arc::clone(self)).map_err(|source| PreviewError::Connect {
                path: root.to_owned(),
                source,
            })?;
        let result = cloud::populate(path, children)
            .map_err(|source| PreviewError::Populate {
                path: root.to_owned(),
                source,
            })
            .and_then(|()| visit(self));
        cloud::disconnect(key).map_err(|source| PreviewError::Disconnect {
            path: root.to_owned(),
            source,
        })?;
        result
    }
}

fn preview(
    root: &Path,
    client: Client,
    visit: impl FnOnce(&Session) -> Result<(), PreviewError>,
) -> Result<(), PreviewError> {
    let session = Arc::new(Session {
        client,
        paths: Mutex::new(HashMap::from([(FolderId::ROOT, root.to_owned())])),
        opened: Mutex::new(BTreeMap::new()),
    });
    let path = HSTRING::from(root.as_os_str());
    let folders = session.client.list(FolderId::ROOT)?;
    session.record(FolderId::ROOT, &folders)?;
    fs::create_dir(root).map_err(|source| PreviewError::Create {
        path: root.to_owned(),
        source,
    })?;
    let identity = directory::identity(root)?;
    if let Err(source) = cloud::register(&path) {
        directory::remove(root, identity)?;
        return Err(PreviewError::Register {
            path: root.to_owned(),
            source,
        });
    }
    let result = session.project(root, &path, visit, &folders);
    if matches!(result, Err(PreviewError::Disconnect { .. })) {
        return result;
    }
    cloud::unregister(&path).map_err(|source| PreviewError::Unregister {
        path: root.to_owned(),
        source,
    })?;
    let opened = std::mem::take(
        &mut *session
            .opened
            .lock()
            .expect("invariant: open directories are recorded"),
    );
    for (directory, file) in opened.into_iter().rev() {
        directory::remove(&directory, identity.child(file))?;
    }
    directory::remove(root, identity)?;
    result
}

pub fn browse(root: &Path, transport: &[OsString]) -> Result<(), PreviewError> {
    match browser::prepare(root)? {
        browser::Browser::Running => browser::open(root),
        browser::Browser::New(signal) => run(root, &View::Browse(signal), transport),
    }
}

pub fn mount(root: &Path, transport: &[OsString]) -> Result<(), PreviewError> {
    run(root, &View::Mount, transport)
}

pub fn pick(root: &Path, transport: &[OsString]) -> Result<(), PreviewError> {
    run(root, &View::Pick, transport)
}

fn run(root: &Path, view: &View, transport: &[OsString]) -> Result<(), PreviewError> {
    if !root.is_absolute() || root.file_name().is_none() {
        return Err(PreviewError::Root(root.to_owned()));
    }
    let (client, mut child) = Client::connect(transport)?;
    let result = preview(root, client, |session| session.view(root, view));
    child.kill().map_err(PreviewError::Stop)?;
    child.wait().map_err(PreviewError::Wait)?;
    result
}

pub fn show_dialog(root: &Path) -> Result<(), PreviewError> {
    let Some(label) = root.file_name() else {
        return Err(PreviewError::Root(root.to_owned()));
    };
    let title = format!("Choose a project on {}", label.to_string_lossy());
    let selected = dialog::pick(&HSTRING::from(root.as_os_str()), &title).map_err(|source| {
        PreviewError::Dialog {
            path: root.to_owned(),
            source,
        }
    })?;
    serde_json::to_writer(io::stdout().lock(), &selected).map_err(PreviewError::WriteChoice)
}

#[cfg(test)]
#[path = "../tests/explorer.rs"]
mod tests;
