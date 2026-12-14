mod catalog;
mod dav;
#[expect(
    unsafe_code,
    reason = "AppKit delegates use Objective-C callbacks retained for the duration of the modal panel"
)]
mod panel;

use crate::{
    FolderId,
    transport::{Client, ConnectError},
};
use catalog::Catalog;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    fmt, fs,
    io::{self, BufReader, Write},
    net::Ipv4Addr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, runtime::Builder};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Mode {
    Browse,
    Mount,
    Pick,
}

#[derive(Debug, thiserror::Error)]
pub enum MountError {
    #[error("the mount needs a new absolute path, got {}",.0.display())]
    Root(PathBuf),
    #[error("create directory {}",path.display())]
    Create {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("inspect volume {}",path.display())]
    Inspect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("a different directory or volume has replaced the preview at {}",.0.display())]
    Replaced(PathBuf),
    #[error("remove the empty mount point {}",path.display())]
    Remove {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("launch {tool} for {}",path.display())]
    Launch {
        tool: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{tool} exited with {status} for {}",path.display())]
    Command {
        tool: &'static str,
        path: PathBuf,
        status: ExitStatus,
    },
    #[error("start the local filesystem adapter")]
    Runtime(#[source] io::Error),
    #[error("listen for the macOS filesystem client on loopback")]
    Listen(#[source] io::Error),
    #[error("inspect local mount endpoint")]
    Address(#[source] io::Error),
    #[error("wait for the folder transport")]
    Monitor(#[source] rustix::io::Errno),
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error(transparent)]
    Lookup(#[from] catalog::LookupError),
    #[error(transparent)]
    Panel(#[from] panel::PanelError),
}

fn report(message: fmt::Arguments<'_>) {
    writeln!(io::stderr(), "{message}")
        .expect("invariant: folder adapter diagnostics are writable");
}

fn command(tool: &'static str, root: &Path, args: &[&str]) -> Result<(), MountError> {
    let output = Command::new(tool)
        .args(args)
        .arg(root)
        .output()
        .map_err(|source| MountError::Launch {
            tool,
            path: root.to_owned(),
            source,
        })?;
    if !output.status.success() {
        return Err(MountError::Command {
            tool,
            path: root.to_owned(),
            status: output.status,
        });
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
}

fn identity(root: &Path) -> Result<Identity, MountError> {
    let metadata = fs::symlink_metadata(root).map_err(|source| MountError::Inspect {
        path: root.to_owned(),
        source,
    })?;
    Ok(Identity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

fn wait(root: &Path, mounted: Identity, catalog: &Mutex<Catalog>) -> Result<(), MountError> {
    let input = io::stdin();
    let mut watch = [PollFd::new(&input, PollFlags::IN)];
    let timeout = Timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };
    while identity(root)? == mounted {
        if poll(&mut watch, Some(&timeout)).map_err(MountError::Monitor)? == 0 {
            continue;
        }
        let _idle = catalog
            .lock()
            .expect("invariant: the Finder catalog is intact");
        if poll(&mut watch, Some(&Timespec::default())).map_err(MountError::Monitor)? != 0 {
            break;
        }
    }
    Ok(())
}

fn view(
    root: &Path,
    mounted: Identity,
    mode: Mode,
    catalog: &Mutex<Catalog>,
) -> Result<Option<String>, MountError> {
    match mode {
        Mode::Mount | Mode::Browse => {
            if matches!(mode, Mode::Browse) {
                command("/usr/bin/open", root, &[])?;
            }
            wait(root, mounted, catalog)?;
            Ok(None)
        }
        Mode::Pick => {
            let Some(components) = panel::choose(root)? else {
                return Ok(None);
            };
            if identity(root)? != mounted {
                return Err(MountError::Replaced(root.to_owned()));
            }
            let path = catalog
                .lock()
                .expect("invariant: the Finder catalog is intact")
                .resolve(&components)?;
            Ok(Some(path))
        }
    }
}

fn project<T>(
    root: &Path,
    client: Client,
    visit: impl FnOnce(Identity, &Mutex<Catalog>) -> Result<T, MountError>,
) -> Result<T, MountError> {
    let Some(label) = root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|_| root.is_absolute())
    else {
        return Err(MountError::Root(root.to_owned()));
    };
    let mut tree = Catalog::new(client, label.to_owned());
    tree.list(FolderId::ROOT)?;
    let catalog = Arc::new(Mutex::new(tree));
    let runtime = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(MountError::Runtime)?;
    let listener = runtime
        .block_on(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
        .map_err(MountError::Listen)?;
    let address = listener
        .local_addr()
        .map_err(MountError::Address)?
        .to_string();
    let prefix = format!("/{}", Uuid::now_v7().simple());
    let url = format!("http://{address}{prefix}/");
    let app = dav::router(Arc::clone(&catalog), address, prefix);
    let service = runtime.spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            report(format_args!("Finder filesystem server: {error:?}"));
        }
    });
    fs::create_dir(root).map_err(|source| MountError::Create {
        path: root.to_owned(),
        source,
    })?;
    let local = identity(root)?;
    let flags = "rdonly,nobrowse,nosuid,nodev,noexec";
    let result = command(
        "/sbin/mount_webdav",
        root,
        &["-S", "-o", flags, "-v", label, &url],
    )
    .and_then(|()| {
        let mounted = identity(root)?;
        if mounted.device == local.device {
            return Err(MountError::Replaced(root.to_owned()));
        }
        let result = visit(mounted, &catalog);
        if identity(root)? == mounted {
            command("/sbin/umount", root, &[])?;
        }
        result
    });
    service.abort();
    if identity(root)? != local {
        return Err(MountError::Replaced(root.to_owned()));
    }
    fs::remove_dir(root).map_err(|source| MountError::Remove {
        path: root.to_owned(),
        source,
    })?;
    result
}

pub fn receive(root: &Path, mode: Mode) -> Result<(), MountError> {
    let client = Client::from_streams(BufReader::new(io::stdin()), io::stdout())?;
    let selection = project(root, client, |mounted, catalog| {
        view(root, mounted, mode, catalog)
    })?;
    if let Some(path) = selection {
        panel::show_selection(&path);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/finder.rs"]
mod tests;
