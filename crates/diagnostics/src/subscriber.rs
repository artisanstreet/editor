use crate::RecentLines;
use tracing::subscriber::Interest;
use tracing::{Event, Metadata, Subscriber};
use tracing_error::ErrorLayer;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::fmt::writer::MakeWriterExt as _;
use tracing_subscriber::layer::{Context, Filter, Layer, SubscriberExt as _};
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, Registry};

pub struct ExtraLayer {
    pub layer: Box<dyn Layer<Registry> + Send + Sync>,
    pub target: &'static str,
    pub listening: fn() -> bool,
}

impl std::fmt::Debug for ExtraLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExtraLayer")
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

struct Heard {
    target: &'static str,
}

impl<S> Filter<S> for Heard {
    fn enabled(&self, meta: &Metadata<'_>, _: &Context<'_, S>) -> bool {
        meta.target() == self.target
    }

    fn callsite_enabled(&self, meta: &'static Metadata<'static>) -> Interest {
        if meta.target() == self.target {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn event_enabled(&self, event: &Event<'_>, _: &Context<'_, S>) -> bool {
        event.metadata().target() == self.target
    }
}

struct Gate {
    target: &'static str,
    listening: fn() -> bool,
    logged: EnvFilter,
}

impl<S: Subscriber> Layer<S> for Gate {
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if metadata.target() == self.target {
            Interest::sometimes()
        } else {
            <EnvFilter as Layer<S>>::register_callsite(&self.logged, metadata)
        }
    }

    fn enabled(&self, metadata: &Metadata<'_>, _: Context<'_, S>) -> bool {
        metadata.target() != self.target || (self.listening)()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SubscribeError {
    #[error("install the tracing subscriber")]
    Install {
        #[source]
        source: tracing_subscriber::util::TryInitError,
    },
}

#[derive(Debug, thiserror::Error)]
enum FilterError {
    #[error("RUST_LOG is not Unicode")]
    NotUnicode,
    #[error("parse RUST_LOG {directives:?}")]
    Parse {
        directives: String,
        #[source]
        source: tracing_subscriber::filter::ParseError,
    },
}

fn filter(default: &str) -> (EnvFilter, Option<FilterError>) {
    match std::env::var("RUST_LOG") {
        Err(std::env::VarError::NotPresent) => (EnvFilter::new(default), None),
        Err(std::env::VarError::NotUnicode(_)) => {
            (EnvFilter::new(default), Some(FilterError::NotUnicode))
        }
        Ok(directives) => match EnvFilter::try_new(&directives) {
            Ok(filter) => (filter, None),
            Err(source) => (
                EnvFilter::new(default),
                Some(FilterError::Parse { directives, source }),
            ),
        },
    }
}

pub fn subscribe<W>(default_filter: &str, writer: W) -> Result<RecentLines, SubscribeError>
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let recent = RecentLines::default();
    let (filter, problem) = filter(default_filter);
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(writer.and(recent.clone()))
        .finish()
        .with(ErrorLayer::default())
        .try_init()
        .map_err(|source| SubscribeError::Install { source })?;
    warn_about(problem, default_filter);
    Ok(recent)
}

pub fn subscribe_with<W>(
    default_filter: &str,
    writer: W,
    extra: ExtraLayer,
) -> Result<RecentLines, SubscribeError>
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let recent = RecentLines::default();
    let (filter, problem) = filter(default_filter);
    let ExtraLayer {
        layer,
        target,
        listening,
    } = extra;
    tracing_subscriber::registry()
        .with(layer.with_filter(Heard { target }))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(writer.and(recent.clone()))
                .with_filter(filter.clone()),
        )
        .with(ErrorLayer::default().with_filter(filter.clone()))
        .with(Gate {
            target,
            listening,
            logged: filter,
        })
        .try_init()
        .map_err(|source| SubscribeError::Install { source })?;
    warn_about(problem, default_filter);
    Ok(recent)
}

fn warn_about(problem: Option<FilterError>, default_filter: &str) {
    if let Some(problem) = problem {
        let error: &dyn std::error::Error = &problem;
        tracing::warn!(
            error,
            default = default_filter,
            "using the default log filter"
        );
    }
}
