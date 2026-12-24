use desktop_service::{
    broker::{RunError, run},
    platform::{Current, Platform},
};
use std::process::ExitCode;

fn serve() -> Result<(), RunError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| RunError::Listen(Box::new(error)))?;
    runtime.block_on(async {
        let listener = Current::listener().map_err(|error| RunError::Listen(Box::new(error)))?;
        let sessions = Current::sessions().map_err(|error| RunError::Sessions(Box::new(error)))?;
        let launcher = Current::launcher().map_err(|error| RunError::Launcher(Box::new(error)))?;
        run(
            &Current::settings(),
            listener,
            sessions,
            launcher,
            Current::attention(),
        )
        .await
    })
}

#[cfg(any(windows, target_os = "macos"))]
fn keep_forge() -> Option<ExitCode> {
    use desktop_service::startup::{KEEP_FORGE, host};
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next()? != KEEP_FORGE {
        return None;
    }
    let Err(error) = host(arguments);
    let error = diagnostics::chain(&error);
    tracing::error!(error, "start Forge before sign-in");
    report(&error);
    Some(ExitCode::FAILURE)
}

#[cfg(any(windows, target_os = "macos"))]
#[expect(
    clippy::print_stderr,
    reason = "a problem before the log opens is only visible to whoever started this program"
)]
fn report(error: &str) {
    eprintln!("error: {error}");
}

fn main() -> ExitCode {
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(ended) = keep_forge() {
        return ended;
    }
    match Current::run(serve) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "run the desktop service");
            ExitCode::FAILURE
        }
    }
}
