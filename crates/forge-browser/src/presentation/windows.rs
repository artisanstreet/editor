use super::{Connection, IconError, IdentifyError, Presentation, icon, output};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use tokio::process::Command;

#[derive(Deserialize)]
struct Executable {
    product: String,
    computer: String,
    png: Option<String>,
}

#[cfg(windows)]
fn powershell() -> Command {
    let windows = std::env::var_os("SystemRoot").map_or_else(
        || std::path::PathBuf::from(r"C:\Windows"),
        std::path::PathBuf::from,
    );
    let mut command = Command::new(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    command.creation_flags(0x0800_0000);
    command
}

#[cfg(target_os = "linux")]
pub(super) fn powershell() -> Command {
    Command::new("/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe")
}

pub(super) async fn identify(connection: Connection) -> Result<Presentation, IdentifyError> {
    let mut command = powershell();
    command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
    command.arg(format!(
        "$clientPort = {}; $serverPort = {}; {}",
        connection.client,
        connection.server,
        include_str!("windows.ps1")
    ));
    let raw = output("Windows PowerShell", command).await?;
    if raw.is_empty() {
        return Err(IdentifyError::NotFound);
    }
    let app: Executable = serde_json::from_slice(&raw).map_err(IdentifyError::Metadata)?;
    let artwork = app
        .png
        .map(|png| {
            let bytes = STANDARD.decode(png).map_err(IconError::Base64)?;
            icon(&bytes)
        })
        .transpose();
    Ok(Presentation::new(&app.product, &app.computer, artwork))
}
