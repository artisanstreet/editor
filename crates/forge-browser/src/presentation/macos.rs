use super::{Connection, IdentifyError, Presentation, computer, icon, output, read_icon};
use std::path::Path;
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub(crate) enum BundleError {
    #[error("the browser's application path is not UTF-8")]
    Encoding(#[source] std::str::Utf8Error),
    #[error("read the connection's process id from lsof")]
    Process(#[source] std::num::ParseIntError),
    #[error("prepare the browser icon")]
    Directory(#[source] std::io::Error),
}

fn owner(table: &str, connection: Connection) -> Result<u32, IdentifyError> {
    let endpoint = format!(
        "n127.0.0.1:{}->127.0.0.1:{}",
        connection.client, connection.server
    );
    let mut pid = None;
    for line in table.lines() {
        if let Some(value) = line.strip_prefix('p') {
            pid = Some(value);
        } else if line == endpoint {
            return pid
                .ok_or(IdentifyError::NotFound)?
                .parse::<u32>()
                .map_err(|error| IdentifyError::Bundle(BundleError::Process(error)));
        }
    }
    Err(IdentifyError::NotFound)
}

fn text(bytes: &[u8]) -> Result<&str, IdentifyError> {
    std::str::from_utf8(bytes)
        .map(str::trim)
        .map_err(|error| IdentifyError::Bundle(BundleError::Encoding(error)))
}

async fn artwork(bundle: &Path) -> Result<Option<artisan_api::BrowserIcon>, IdentifyError> {
    let mut properties = Command::new("/usr/bin/plutil");
    properties
        .args(["-extract", "CFBundleIconFile", "raw", "-o", "-"])
        .arg(bundle.join("Contents/Info.plist"));
    let bytes = output("plutil", properties).await?;
    let file = Path::new(text(&bytes)?)
        .file_name()
        .ok_or(IdentifyError::NotFound)?;
    let path = bundle
        .join("Contents/Resources")
        .join(file)
        .with_extension("icns");
    let temp = tempfile::tempdir()
        .map_err(|error| IdentifyError::Bundle(BundleError::Directory(error)))?;
    let png = temp.path().join("icon.png");
    let mut convert = Command::new("/usr/bin/sips");
    convert
        .args(["-s", "format", "png", "-Z", "48"])
        .arg(&path)
        .arg("--out")
        .arg(&png);
    output("sips", convert).await?;
    match read_icon(&png).and_then(|data| icon(&data)) {
        Ok(artwork) => Ok(Some(artwork)),
        Err(error) => {
            tracing::warn!(
                "could not load the browser icon: {}",
                diagnostics::chain(&error)
            );
            Ok(None)
        }
    }
}

pub(super) async fn identify(connection: Connection) -> Result<Presentation, IdentifyError> {
    let mut sockets = Command::new("/usr/sbin/lsof");
    sockets
        .args(["-nP", "-a", "-sTCP:ESTABLISHED", "-Fpn"])
        .arg(format!("-iTCP:{}", connection.server));
    let table = output("lsof", sockets).await?;
    let pid = owner(text(&table)?, connection)?;
    let mut process = Command::new("/bin/ps");
    process.args(["-o", "comm=", "-p"]).arg(pid.to_string());
    let bytes = output("ps", process).await?;
    let bundle = Path::new(text(&bytes)?)
        .ancestors()
        .filter(|path| path.extension().is_some_and(|ext| ext == "app"))
        .last()
        .ok_or(IdentifyError::NotFound)?;
    let product = bundle
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or(IdentifyError::NotFound)?;
    let artwork = match artwork(bundle).await {
        Ok(value) => value,
        Err(error) => {
            tracing::debug!(
                "could not read the browser icon: {}",
                diagnostics::chain(&error)
            );
            None
        }
    };
    Ok(Presentation::new(product, &computer(), Ok(artwork)))
}
