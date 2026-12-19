use crate::core::{DataDirError, EditorFiles};
use artisan_account::network::telemetry::{CrashFrame, TelemetryEvent};
use artisan_paths::App;
use diagnostics::{
    CrashRecord, EndedRun, RunMarker, crash_record::CrashRecordError, run_marker::RunMarkerError,
};

#[derive(Debug, thiserror::Error)]
pub(super) enum CollectError {
    #[error("find the Editor's state folder")]
    Paths(#[source] DataDirError),
    #[error("collect the recorded crashes")]
    Records(#[source] CrashRecordError),
    #[error("collect the runs that ended early")]
    Ended(#[source] RunMarkerError),
    #[error("mark this run as started")]
    Begin(#[source] RunMarkerError),
}

#[derive(Default)]
pub(super) struct Collected {
    pub(super) run: Option<RunMarker>,
    pub(super) events: Vec<TelemetryEvent>,
}

pub(super) fn collect(files: &EditorFiles) -> Result<Collected, CollectError> {
    let paths = files.paths().map_err(CollectError::Paths)?;
    let data = paths.state();
    let records = CrashRecord::take_all(data, App::Editor).map_err(CollectError::Records)?;
    let ended = RunMarker::take_ended(data, App::Editor).map_err(CollectError::Ended)?;
    let version = env!("CARGO_PKG_VERSION");
    let now = artisan_api::now().max(0).unsigned_abs();
    let run = RunMarker::begin(data, App::Editor, version, now).map_err(CollectError::Begin)?;
    let unclean = ended
        .into_iter()
        .filter(|run| run.version == version && !records.iter().any(|crash| ended_by(run, crash)))
        .map(|run| TelemetryEvent::UncleanExit {
            version: run.version,
        })
        .collect::<Vec<_>>();
    Ok(Collected {
        run: Some(run),
        events: records.into_iter().map(crashed).chain(unclean).collect(),
    })
}

fn ended_by(run: &EndedRun, crash: &CrashRecord) -> bool {
    crash.pid == run.pid && (run.started_ms..).contains(&crash.at_ms)
}

fn crashed(crash: CrashRecord) -> TelemetryEvent {
    let (version, commit) = crash
        .version
        .strip_suffix(')')
        .and_then(|stamped| stamped.split_once(" ("))
        .unwrap_or((&crash.version, "unknown"));
    TelemetryEvent::Crashed {
        location: crash.location,
        version: version.to_owned(),
        commit: commit.to_owned(),
        frames: crash
            .frames
            .into_iter()
            .map(|frame| CrashFrame {
                module: frame.module,
                offset: format!("{:#x}", frame.offset),
            })
            .collect(),
    }
}
