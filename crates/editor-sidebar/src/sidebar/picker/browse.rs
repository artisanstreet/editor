use super::{Directory, Location, OperationError, Session};
use artisan_folders::Opened;
use editor_core::{
    client::{ForgeClient, ForgeFault},
    runtime::runtime,
};
use std::sync::Arc;

#[derive(Debug)]
pub(crate) enum Mode {
    Browser,
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    Local(std::path::PathBuf),
    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    Remote(std::path::PathBuf),
}

impl Mode {
    pub(crate) const fn native(&self) -> bool {
        !matches!(self, Self::Browser)
    }
}

pub(crate) enum Request {
    Open(Mode),
    List(Location),
    Legacy(Option<String>),
}

impl Session {
    fn attach(opened: Opened, client: ForgeClient) -> Arc<Self> {
        let session = opened.session;
        let (release, interest) = tokio::sync::watch::channel(());
        runtime().spawn(async move {
            release.closed().await;
            if let Err(error) = client.close_folders(session).await {
                tracing::warn!(error = %diagnostics::chain(&error), "Forge could not release the project picker");
            }
        });
        Arc::new(Self {
            opened,
            _interest: interest,
        })
    }
}

impl Request {
    pub(crate) async fn run(
        self,
        client: ForgeClient,
        machine: String,
    ) -> Result<Option<Directory>, OperationError> {
        let location = match self {
            Self::Open(mode) => {
                #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
                if let Mode::Local(executable) = &mode {
                    match artisan_folders::pick_local(executable, &machine).await {
                        Ok(selected) => return Ok(selected.map(Directory::Local)),
                        Err(error) => {
                            tracing::warn!(error = %diagnostics::chain(&error), "Opening the project browser after the local folder dialog failed");
                        }
                    }
                }
                #[cfg(any(target_arch = "wasm32", target_os = "ios"))]
                let (Mode::Browser, _machine) = (mode, machine);
                let opened = match client.open_folders().await {
                    Ok(opened) => opened?,
                    Err(error) if error.fault() == ForgeFault::Unrecognised => {
                        return legacy(&client, None).await.map(Some);
                    }
                    Err(error) => return Err(error.into()),
                };
                let session = Session::attach(opened, client.clone());
                #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
                if let Mode::Remote(executable) = mode {
                    match super::native::pick(executable, client.clone(), machine, &session.opened)
                        .await
                    {
                        Ok(Some(folder))
                            if folder == artisan_folders::FolderId::ROOT
                                && session.opened.root == artisan_folders::Root::Drives =>
                        {
                            return list(
                                &client,
                                Location {
                                    trail: Vec::new(),
                                    session,
                                },
                            )
                            .await
                            .map(Some);
                        }
                        Ok(selected) => {
                            return Ok(
                                selected.map(|folder| Directory::Selected { session, folder })
                            );
                        }
                        Err(error) => {
                            tracing::warn!(error = %diagnostics::chain(&error), "Opening the project browser after the native projection failed");
                        }
                    }
                }
                Location::home(session)
            }
            Self::List(location) => location,
            Self::Legacy(path) => return legacy(&client, path.as_deref()).await.map(Some),
        };
        list(&client, location).await.map(Some)
    }
}

async fn list(client: &ForgeClient, location: Location) -> Result<Directory, OperationError> {
    let folders = client.folders(location.selection()).await??;
    Ok(Directory::Forge { location, folders })
}

async fn legacy(client: &ForgeClient, path: Option<&str>) -> Result<Directory, OperationError> {
    let mut listing = client.list_dir(path).await?;
    listing
        .entries
        .retain(|entry| entry.is_dir && !entry.name.starts_with('.'));
    Ok(Directory::Legacy(listing))
}
