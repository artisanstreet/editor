use super::forecast::Reading;
use super::history::{Activity, History, HistoryError, KeyedReading, ScannedLog, WindowKey};
use artisan_api::{EngineId, Timestamp, UsageCadence};
use serde_json::Value;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

mod fields;

const MILLION: f64 = 1_000_000.0;
const SCAN_BATCH: usize = 64;
const CHECKPOINT_BATCH: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LogLine {
    Turn {
        activity: Activity,
        readings: Vec<KeyedReading>,
    },
    Other,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum BackfillError {
    #[error("store backfilled {engine} usage")]
    Store {
        engine: EngineId,
        #[source]
        source: HistoryError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScanLogError {
    #[error("walk {engine} logs under {}", root.display())]
    Walk {
        engine: EngineId,
        root: PathBuf,
        #[source]
        source: walkdir::Error,
    },
    #[error("read {engine} log {}", path.display())]
    Read {
        engine: EngineId,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Backfilled {
    pub(crate) files: usize,
    pub(crate) turns: usize,
}

fn roots(engine: EngineId, home: &Path) -> Vec<PathBuf> {
    match engine {
        EngineId::Claude => vec![home.join(".claude").join("projects")],
        EngineId::Codex => vec![
            home.join(".codex").join("sessions"),
            home.join(".codex").join("archived_sessions"),
        ],
        EngineId::OpenCode | EngineId::Antigravity => Vec::new(),
    }
}

pub(crate) fn backfill(
    history: &History,
    engine: EngineId,
    home: &Path,
    changed_since: SystemTime,
    on_error: &mut dyn FnMut(ScanLogError),
) -> Result<Backfilled, BackfillError> {
    let mut done = Backfilled::default();
    let mut files = Vec::new();
    for root in roots(engine, home).into_iter().filter(|root| root.is_dir()) {
        for entry in walkdir::WalkDir::new(&root) {
            let entry = match entry {
                Ok(entry) => entry,
                Err(source) => {
                    on_error(ScanLogError::Walk {
                        engine,
                        root: root.clone(),
                        source,
                    });
                    continue;
                }
            };
            let path = entry.path();
            if !entry.file_type().is_file() || path.extension().is_none_or(|ext| ext != "jsonl") {
                continue;
            }
            let length = match entry.metadata().map(|meta| (meta.modified(), meta.len())) {
                Ok((Ok(modified), _)) if modified < changed_since => continue,
                Ok((Ok(_), length)) => length,
                Ok((Err(source), _)) => {
                    on_error(ScanLogError::Read {
                        engine,
                        path: path.to_owned(),
                        source,
                    });
                    continue;
                }
                Err(source) => {
                    on_error(ScanLogError::Walk {
                        engine,
                        root: root.clone(),
                        source,
                    });
                    continue;
                }
            };
            let lossy = path.to_str().is_none();
            if lossy {
                scan_files(history, engine, &mut files, &mut done, on_error)?;
            }
            files.push((entry.into_path(), length));
            if files.len() == SCAN_BATCH || lossy {
                scan_files(history, engine, &mut files, &mut done, on_error)?;
            }
        }
    }
    scan_files(history, engine, &mut files, &mut done, on_error)?;
    Ok(done)
}

fn scan_files(
    history: &History,
    engine: EngineId,
    files: &mut Vec<(PathBuf, u64)>,
    done: &mut Backfilled,
    on_error: &mut dyn FnMut(ScanLogError),
) -> Result<(), BackfillError> {
    if files.is_empty() {
        return Ok(());
    }
    let offsets = history
        .scanned_offsets(engine, files.iter().map(|(path, _)| path.as_path()))
        .map_err(|source| BackfillError::Store { engine, source })?;
    let save = |logs: &[ScannedLog]| {
        history
            .record_scans(engine, logs)
            .map_err(|source| BackfillError::Store { engine, source })
    };
    let mut pending = Vec::new();
    for ((path, length), stored) in files.drain(..).zip(offsets) {
        let log = match scan_file(engine, path, length, stored) {
            Ok(Some(log)) => log,
            Ok(None) => continue,
            Err(error) => {
                on_error(error);
                continue;
            }
        };
        done.files += 1;
        done.turns += log.activity.len();
        let small = log.can_batch();
        if !small || pending.len() == CHECKPOINT_BATCH {
            save(&pending)?;
            pending.clear();
        }
        if small {
            pending.push(log);
        } else {
            save(std::slice::from_ref(&log))?;
        }
    }
    save(&pending)
}

fn scan_file(
    engine: EngineId,
    path: PathBuf,
    observed_len: u64,
    stored: u64,
) -> Result<Option<ScannedLog>, ScanLogError> {
    if cfg!(unix) && stored == observed_len {
        return Ok(None);
    }
    let read = |source| ScanLogError::Read {
        engine,
        path: path.clone(),
        source,
    };
    let mut file = std::fs::File::open(&path).map_err(read)?;
    let length = file.metadata().map_err(read)?.len();
    let start = if stored > length { 0 } else { stored };
    if stored == length {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(start)).map_err(read)?;
    let mut reader = BufReader::new(file);
    let mut offset = start;
    let mut line = String::new();
    let mut activity = Vec::new();
    let mut readings = Vec::new();
    loop {
        line.clear();
        let read_bytes = reader.read_line(&mut line).map_err(read)?;
        if read_bytes == 0 || !line.ends_with('\n') {
            break;
        }
        offset += u64::try_from(read_bytes).expect("invariant: a line length fits u64");
        let parsed = match engine {
            EngineId::Claude => claude_line(&line),
            EngineId::Codex => codex_line(&line),
            EngineId::OpenCode | EngineId::Antigravity => LogLine::Other,
        };
        if let LogLine::Turn {
            activity: turn,
            readings: seen,
        } = parsed
        {
            activity.push(turn);
            readings.extend(seen);
        }
    }
    release_cache(reader.get_ref(), &path, start, length);
    if offset == start && start == stored {
        return Ok(None);
    }
    Ok(Some(ScannedLog {
        path,
        offset,
        activity,
        readings,
    }))
}

#[cfg(target_os = "linux")]
fn release_cache(file: &std::fs::File, path: &Path, start: u64, end: u64) {
    let page_size =
        u64::try_from(rustix::param::page_size()).expect("invariant: Linux page sizes fit u64");
    let page_start = start - start % page_size;
    if let Some(len) = std::num::NonZeroU64::new(end - page_start)
        && let Err(error) =
            rustix::fs::fadvise(file, page_start, Some(len), rustix::fs::Advice::DontNeed)
    {
        tracing::debug!(path = %path.display(), %error, "dropping a scanned log from the page cache");
    }
}

#[cfg(not(target_os = "linux"))]
const fn release_cache(_file: &std::fs::File, _path: &Path, _start: u64, _end: u64) {}

#[must_use]
pub(crate) fn claude_line(line: &str) -> LogLine {
    if !line.contains("\"assistant\"") || !line.contains("\"usage\"") {
        return LogLine::Other;
    }
    let Ok(json) = fields::claude(line) else {
        return LogLine::Other;
    };
    let message = &json["message"];
    let (Some("assistant"), Some(id), Some(model), Some(at)) = (
        json["type"].as_str(),
        message["id"].as_str(),
        message["model"].as_str(),
        json["timestamp"].as_str().and_then(timestamp),
    ) else {
        return LogLine::Other;
    };
    if model.starts_with('<') {
        return LogLine::Other;
    }
    let usage = &message["usage"];
    let tokens = |field: &str| usage[field].as_f64().unwrap_or(0.0);
    let created = tokens("cache_creation_input_tokens");
    let (short_lived, long_lived) = match (
        usage["cache_creation"]["ephemeral_5m_input_tokens"].as_f64(),
        usage["cache_creation"]["ephemeral_1h_input_tokens"].as_f64(),
    ) {
        (Some(short), Some(long)) => (short, long),
        (Some(_) | None, None) | (None, Some(_)) => (created, 0.0),
    };
    let weight = claude_model_factor(model)
        * weighted(&[
            (1.0, tokens("input_tokens")),
            (1.25, short_lived),
            (2.0, long_lived),
            (0.1, tokens("cache_read_input_tokens")),
            (5.0, tokens("output_tokens")),
        ]);
    LogLine::Turn {
        activity: Activity {
            id: id.to_owned(),
            at,
            model: model.to_owned(),
            weight,
        },
        readings: Vec::new(),
    }
}

fn weighted(terms: &[(f64, f64)]) -> f64 {
    terms
        .iter()
        .fold(0.0, |sum, (price, tokens)| price.mul_add(*tokens, sum))
        / MILLION
}

fn claude_model_factor(model: &str) -> f64 {
    let model = model.to_ascii_lowercase();
    if model.contains("haiku") {
        1.0
    } else if model.contains("sonnet") {
        3.0
    } else {
        5.0
    }
}

#[must_use]
pub(crate) fn codex_line(line: &str) -> LogLine {
    if !line.contains("\"token_count\"") {
        return LogLine::Other;
    }
    let Ok(json) = fields::codex(line) else {
        return LogLine::Other;
    };
    let payload = &json["payload"];
    let last = &payload["info"]["last_token_usage"];
    let (Some("token_count"), Some(stamp), Some(at), Some(total)) = (
        payload["type"].as_str(),
        json["timestamp"].as_str(),
        json["timestamp"].as_str().and_then(timestamp),
        payload["info"]["total_token_usage"]["total_tokens"].as_u64(),
    ) else {
        return LogLine::Other;
    };
    let tokens = |field: &str| last[field].as_f64().unwrap_or(0.0);
    let cached = tokens("cached_input_tokens");
    let weight = weighted(&[
        (1.0, (tokens("input_tokens") - cached).max(0.0)),
        (0.1, cached),
        (8.0, tokens("output_tokens")),
    ]);
    LogLine::Turn {
        activity: Activity {
            id: format!("{stamp}:{total}"),
            at,
            model: String::new(),
            weight,
        },
        readings: codex_readings(&payload["rate_limits"], at),
    }
}

fn codex_readings(limits: &Value, at: Timestamp) -> Vec<KeyedReading> {
    let scope = limits["limit_name"]
        .as_str()
        .filter(|name| !name.is_empty());
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|slot| {
            let window = &limits[slot];
            let used_percent = window["used_percent"].as_f64()?;
            let cadence = match window["window_minutes"].as_u64() {
                Some(300) => UsageCadence::Session,
                Some(10_080) => UsageCadence::Week,
                _ => UsageCadence::Other,
            };
            Some(KeyedReading {
                key: WindowKey::new(cadence, scope),
                reading: Reading {
                    at,
                    used_percent: used_percent.clamp(0.0, 100.0),
                    resets_at: window["resets_at"].as_i64().map(|seconds| seconds * 1_000),
                },
            })
        })
        .collect()
}

fn timestamp(text: &str) -> Option<Timestamp> {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) else {
        return None;
    };
    Some(at.timestamp_millis())
}

#[cfg(test)]
#[path = "../../tests/usage/backfill.rs"]
mod tests;
