use forge_desktop::shared::{Current, run_helper};
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    match run_helper::<desktop_service::platform::Current, Current>().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "share the desktop");
            ExitCode::FAILURE
        }
    }
}
