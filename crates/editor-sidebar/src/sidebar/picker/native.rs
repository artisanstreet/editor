use artisan_folders::{FolderId, Opened, Selection, SourceError};
use editor_core::client::ForgeClient;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub(super) enum OpenError {
    #[error("run the native project picker")]
    Worker(#[from] tokio::task::JoinError),
    #[error(transparent)]
    Picker(#[from] artisan_folders::PickError),
}

pub(super) async fn pick(
    executable: std::path::PathBuf,
    client: ForgeClient,
    machine: String,
    opened: &Opened,
) -> Result<Option<FolderId>, OpenError> {
    let runtime = tokio::runtime::Handle::current();
    let cancellation = CancellationToken::new();
    let _guard = cancellation.clone().drop_guard();
    let session = opened.session;
    let home = opened.home.clone();
    let stop = cancellation.clone();
    let source = Box::new(move |folder| {
        let selection = Selection { session, folder };
        runtime.block_on(async {
            tokio::select! {
                () = stop.cancelled() => Err(SourceError::Cancelled),
                result = tokio::time::timeout(Duration::from_secs(12), client.folders(selection)) => {
                    result.map_err(SourceError::Timeout)?
                        .map_err(|error| SourceError::Network(Box::new(error)))?
                        .map_err(SourceError::Declined)
                }
            }
        })
    });
    let result = tokio::task::spawn_blocking(move || {
        artisan_folders::pick_remote(&executable, &machine, &home, source, &cancellation)
    })
    .await??;
    Ok(result)
}
