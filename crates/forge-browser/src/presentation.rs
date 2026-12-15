use artisan_api::BrowserIcon;
use std::time::Duration;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(windows, target_os = "linux"))]
mod windows;

#[derive(Debug)]
pub(super) struct Presentation {
    pub(super) name: String,
    pub(super) icon: Option<BrowserIcon>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Connection {
    pub(super) client: u16,
    pub(super) server: u16,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum IdentifyError {
    #[error("the browser process was not visible on the loopback connection")]
    NotFound,
    #[error("the browser lookup timed out")]
    Timeout(#[source] tokio::time::error::Elapsed),
    #[error("run {program} to identify the browser")]
    Run {
        program: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("{program} exited with {status}")]
    Exit {
        program: &'static str,
        status: std::process::ExitStatus,
    },
    #[cfg(any(windows, target_os = "linux"))]
    #[error("decode the executable's metadata")]
    Metadata(#[source] serde_json::Error),
    #[cfg(target_os = "linux")]
    #[error("look up the Linux socket owner")]
    Owner(#[source] linux::OwnerError),
    #[cfg(target_os = "linux")]
    #[error("the Linux socket lookup task stopped")]
    Task(#[source] tokio::task::JoinError),
    #[cfg(target_os = "macos")]
    #[error("read the macOS browser bundle")]
    Bundle(#[source] macos::BundleError),
}

#[derive(Debug, thiserror::Error)]
enum IconError {
    #[error("decode the executable icon")]
    Decode(#[source] image::ImageError),
    #[cfg(any(windows, target_os = "linux"))]
    #[error("decode the Windows icon data")]
    Base64(#[source] base64::DecodeError),
    #[cfg(unix)]
    #[error("read the browser icon from {path}")]
    Read {
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[cfg(unix)]
fn read_icon(path: &std::path::Path) -> Result<Vec<u8>, IconError> {
    use std::io::Read as _;
    let read = |source| IconError::Read {
        path: path.to_owned(),
        source,
    };
    let file = std::fs::File::open(path).map_err(read)?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(read)?;
    Ok(bytes)
}

fn icon(bytes: &[u8]) -> Result<BrowserIcon, IconError> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let pixels = reader
        .decode()
        .map_err(IconError::Decode)?
        .resize_exact(
            BrowserIcon::EDGE,
            BrowserIcon::EDGE,
            image::imageops::FilterType::Lanczos3,
        )
        .into_rgba8();
    Ok(BrowserIcon::from_rgba(pixels.into_raw())
        .expect("invariant: resized browser icons are square RGBA images"))
}

fn part(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(64)
        .collect()
}

fn display_name(product: &str, computer: &str) -> String {
    let product = part(product);
    let product = match product.as_str() {
        "" => "Browser",
        "Helium" => "Helium Browser",
        "Brave" => "Brave Browser",
        other => other,
    };
    let computer = part(computer);
    if computer.is_empty() {
        product.to_owned()
    } else {
        format!("{product} on {computer}")
    }
}

fn computer() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}

pub(super) fn fallback(product: &str) -> String {
    let brand = product.split([' ', '/']).next().unwrap_or("");
    let name = match brand {
        "Google" | "Chrome" => "Google Chrome",
        "Microsoft" | "Edge" => "Microsoft Edge",
        "Helium" | "Brave" | "Opera" | "Vivaldi" | "Arc" | "Chromium" => brand,
        _ => "Browser",
    };
    display_name(name, &computer())
}

impl Presentation {
    fn new(product: &str, computer: &str, result: Result<Option<BrowserIcon>, IconError>) -> Self {
        let icon = match result {
            Ok(value) => value,
            Err(error) => {
                tracing::warn!(
                    "could not read browser artwork: {}",
                    diagnostics::chain(&error)
                );
                None
            }
        };
        Self {
            name: display_name(product, computer),
            icon,
        }
    }
}

async fn output(
    program: &'static str,
    mut command: tokio::process::Command,
) -> Result<Vec<u8>, IdentifyError> {
    let result = command
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|source| IdentifyError::Run { program, source })?;
    if result.status.success() {
        Ok(result.stdout)
    } else {
        Err(IdentifyError::Exit {
            program,
            status: result.status,
        })
    }
}

pub(super) async fn identify(connection: Connection) -> Result<Presentation, IdentifyError> {
    #[cfg(windows)]
    let lookup = windows::identify(connection);
    #[cfg(target_os = "linux")]
    let lookup = linux::identify(connection);
    #[cfg(target_os = "macos")]
    let lookup = macos::identify(connection);
    tokio::time::timeout(Duration::from_secs(6), lookup)
        .await
        .map_err(IdentifyError::Timeout)?
}

#[cfg(test)]
#[path = "../tests/presentation/unit.rs"]
mod tests;
