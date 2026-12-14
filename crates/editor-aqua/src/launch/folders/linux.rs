use artisan_folders::Dialog;
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};
use std::{io, path::PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum PanelError {
    #[error("start the Linux file chooser")]
    Runtime(#[source] io::Error),
    #[error("open the desktop file chooser")]
    Portal(#[from] ashpd::Error),
    #[error("the desktop file chooser did not return one directory")]
    Selection,
    #[error("parse the directory URI returned by the desktop")]
    Uri(#[source] url::ParseError),
    #[error("the desktop returned a folder outside the local filesystem")]
    NotMounted,
}

pub(super) fn choose(dialog: &Dialog) -> Result<Option<PathBuf>, PanelError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(PanelError::Runtime)?
        .block_on(open(dialog))
}

async fn open(dialog: &Dialog) -> Result<Option<PathBuf>, PanelError> {
    let mut title = dialog.title().to_owned();
    loop {
        let selected = request(dialog, &title).await?;
        match (dialog, &selected) {
            (Dialog::Remote { root, .. }, Some(path)) if !path.starts_with(root) => {
                title = format!(
                    "Select a folder inside {}",
                    root.file_name()
                        .expect("invariant: a remote volume has a name")
                        .to_string_lossy()
                );
            }
            _ => return Ok(selected),
        }
    }
}

async fn request(dialog: &Dialog, title: &str) -> Result<Option<PathBuf>, PanelError> {
    let mut request = SelectedFiles::open_file()
        .title(title)
        .accept_label("Select Folder")
        .directory(true)
        .multiple(false)
        .modal(true);
    if let Dialog::Remote { initial, .. } = dialog {
        request = request.current_folder(initial)?;
    }
    selected_folder(
        request
            .send()
            .await
            .and_then(|response| response.response()),
    )
}

fn selected_folder(
    response: Result<SelectedFiles, ashpd::Error>,
) -> Result<Option<PathBuf>, PanelError> {
    let selected = match response {
        Ok(files) => files,
        Err(ashpd::Error::Response(ResponseError::Cancelled | ResponseError::Other)) => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let [uri] = selected.uris() else {
        return Err(PanelError::Selection);
    };
    let uri = url::Url::parse(uri.as_str()).map_err(PanelError::Uri)?;
    match uri.to_file_path() {
        Ok(path) => Ok(Some(path)),
        Err(()) => Err(PanelError::NotMounted),
    }
}

#[cfg(test)]
#[path = "../../../tests/launch/folders/linux.rs"]
mod tests;
