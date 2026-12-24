use std::process::ExitCode;

#[cfg(target_os = "macos")]
fn main() -> ExitCode {
    forge_desktop::shared::run_mac_helper()
}

#[cfg(not(target_os = "macos"))]
#[tokio::main]
async fn main() -> ExitCode {
    use forge_desktop::shared::{Current, run_helper};
    if diagnostics::subscribe("info", std::io::stderr).is_err() {
        return ExitCode::FAILURE;
    }
    match run_helper::<desktop_service::platform::Current, Current>().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "share the desktop");
            ExitCode::FAILURE
        }
    }
}
