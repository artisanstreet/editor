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

fn main() -> ExitCode {
    match Current::run(serve) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %diagnostics::chain(&error), "run the desktop service");
            ExitCode::FAILURE
        }
    }
}
