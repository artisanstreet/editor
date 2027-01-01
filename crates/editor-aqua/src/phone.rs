use crate::core::{DataDirError, EditorFiles, StartupPrefetch};
use crate::shell::{application::ShellApplication, host::ShellResources, root::RootViews};

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("find the Editor's data folder")]
    DataDir(#[source] DataDirError),
    #[error("start logging")]
    Logging(#[source] diagnostics::SubscribeError),
    #[error(
        "start logging, and the temporary log failed too: {}",
        diagnostics::chain(record)
    )]
    Unlogged {
        #[source]
        source: diagnostics::SubscribeError,
        record: crate::logging::RecordError,
    },
    #[error("start the Editor window")]
    Start(#[source] aqua::Error),
    #[error("configure the Editor layout")]
    Layout,
    #[error("run the Editor: {message}")]
    Run { message: String },
}

fn start_logging(files: &EditorFiles) -> Result<(), LaunchError> {
    let paths = files.paths().map_err(LaunchError::DataDir)?;
    let recent = crate::logging::init(Some(paths.state())).map_err(|source| {
        match crate::logging::record_in_fallback(&source) {
            Ok(()) => LaunchError::Logging(source),
            Err(record) => LaunchError::Unlogged { source, record },
        }
    })?;
    diagnostics::CrashReporter {
        app: artisan_paths::App::Editor,
        version: concat!(env!("CARGO_PKG_VERSION"), " (", env!("EDITOR_COMMIT"), ")"),
        recent,
        data: paths.state().to_owned(),
    }
    .install();
    Ok(())
}

pub fn launch() -> Result<(), LaunchError> {
    artisan_api::tls::use_hybrid_key_exchange_by_default();
    let files = EditorFiles::default_location().map_err(LaunchError::DataDir)?;
    start_logging(&files)?;
    let launched = run(files);
    if let Err(error) = &launched {
        tracing::error!(
            error = %::diagnostics::chain(error),
            "the Editor could not launch"
        );
    }
    launched
}

fn run(files: EditorFiles) -> Result<(), LaunchError> {
    let prefetch = StartupPrefetch::start(EditorFiles {
        dir: files.dir.clone(),
    });
    let theme = editor_ui::theme::ArtisanTheme::resolved();
    let window = aqua::window::Window::new()
        .title(crate::shell::host::WINDOW_NAME)
        .appearance(aqua::theme::Theme::appearance(&theme));
    let runtime = aqua::App::new()
        .config(aqua::Config::new("com.artisanstreet.editor").window(window))
        .into_runtime()
        .map_err(LaunchError::Start)?;
    let resources = ShellResources::for_runtime(&runtime, 1.0)
        .ok_or(LaunchError::Layout)?
        .with_color_profile(aqua_core::ColorProfile::EncodedSrgb);
    let app = ShellApplication::opening(files, prefetch, resources, RootViews::default(), None);
    runtime
        .run(app)
        .map_err(|message| LaunchError::Run { message })
}
