use super::forecast::{self, HISTORY_WEEKS, HOUR, HourlyActivity, Reading};
use artisan_api::{EngineId, Timestamp, UsageCadence, UsageWindow};
use rusqlite::{Connection, params};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[cfg(test)]
#[path = "../../tests/usage/history.rs"]
mod tests;

const RETENTION: i64 = (HISTORY_WEEKS + 1) * 168 * HOUR;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Activity {
    pub(crate) id: String,
    pub(crate) at: Timestamp,
    pub(crate) model: String,
    pub(crate) weight: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct WindowKey(String);

impl WindowKey {
    pub(crate) fn new(cadence: UsageCadence, scope: Option<&str>) -> Self {
        let cadence = match cadence {
            UsageCadence::Session => "session",
            UsageCadence::Week => "week",
            UsageCadence::Month => "month",
            UsageCadence::Other => "other",
        };
        Self(format!("{cadence}:{}", scope.unwrap_or_default()))
    }

    pub(crate) fn of(window: &UsageWindow) -> Self {
        Self::new(window.cadence, window.scope.as_deref())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KeyedReading {
    pub(crate) key: WindowKey,
    pub(crate) reading: Reading,
}

pub(super) struct ScannedLog {
    pub(super) path: PathBuf,
    pub(super) offset: u64,
    pub(super) activity: Vec<Activity>,
    pub(super) readings: Vec<KeyedReading>,
}

impl ScannedLog {
    pub(super) fn can_batch(&self) -> bool {
        self.activity.len() + self.readings.len() <= 4
            && self.path.as_os_str().len()
                + self
                    .activity
                    .iter()
                    .map(|turn| turn.id.len() + turn.model.len())
                    .sum::<usize>()
                + self
                    .readings
                    .iter()
                    .map(|entry| entry.key.0.len())
                    .sum::<usize>()
                <= 4096
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenHistoryError {
    #[error("open the usage history at {}", path.display())]
    Open {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    #[error("create the usage history schema at {}", path.display())]
    Schema {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum HistoryError {
    #[error("record {engine} usage readings")]
    RecordReadings {
        engine: EngineId,
        #[source]
        source: rusqlite::Error,
    },
    #[error("record {engine} activity from {}", path.display())]
    RecordActivity {
        engine: EngineId,
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    #[error("read scan positions for {files} {engine} logs")]
    ScannedOffsets {
        engine: EngineId,
        files: usize,
        #[source]
        source: rusqlite::Error,
    },
    #[error("load {engine} usage readings")]
    LoadReadings {
        engine: EngineId,
        #[source]
        source: rusqlite::Error,
    },
    #[error("load {engine} activity")]
    LoadActivity {
        engine: EngineId,
        #[source]
        source: rusqlite::Error,
    },
    #[error("prune usage history older than {before}")]
    Prune {
        before: Timestamp,
        #[source]
        source: rusqlite::Error,
    },
}

#[derive(Debug)]
pub(crate) struct History {
    connection: Mutex<Connection>,
}

impl History {
    pub(crate) fn open(path: &Path) -> Result<Self, OpenHistoryError> {
        let connection = Connection::open(path).map_err(|source| OpenHistoryError::Open {
            path: path.to_owned(),
            source,
        })?;
        connection
            .execute_batch(include_str!("sql/schema.sql"))
            .map_err(|source| OpenHistoryError::Schema {
                path: path.to_owned(),
                source,
            })?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn record_readings(
        &self,
        engine: EngineId,
        readings: &[KeyedReading],
    ) -> Result<(), HistoryError> {
        let record = |source| HistoryError::RecordReadings { engine, source };
        let mut connection = self.connection();
        let transaction = connection.transaction().map_err(record)?;
        {
            let mut insert = transaction
                .prepare_cached(include_str!("sql/insert_reading.sql"))
                .map_err(record)?;
            for KeyedReading { key, reading } in readings {
                insert
                    .execute(params![
                        engine.as_str(),
                        key.0,
                        reading.at,
                        reading.used_percent,
                        reading.resets_at
                    ])
                    .map_err(record)?;
            }
        }
        transaction.commit().map_err(record)
    }

    pub(crate) fn scanned_offsets<'a>(
        &self,
        engine: EngineId,
        paths: impl Iterator<Item = &'a Path>,
    ) -> Result<Vec<u64>, HistoryError> {
        let paths = paths.map(Path::to_string_lossy).collect::<Vec<_>>();
        let (sql, arg) = match paths.as_slice() {
            [path] => (
                include_str!("sql/scanned_offset.sql"),
                Cow::Borrowed(path.as_ref()),
            ),
            _ => (
                include_str!("sql/scanned_offsets.sql"),
                Cow::Owned(
                    serde_json::to_string(&paths)
                        .expect("invariant: a list of log path strings serializes to JSON"),
                ),
            ),
        };
        let read = |source| HistoryError::ScannedOffsets {
            engine,
            files: paths.len(),
            source,
        };
        let connection = self.connection();
        let mut query = connection.prepare_cached(sql).map_err(read)?;
        let mut rows = query.query([arg]).map_err(read)?;
        let mut offsets = vec![0; paths.len()];
        while let Some(row) = rows.next().map_err(read)? {
            let index: usize = row.get(0).map_err(read)?;
            let offset: i64 = row.get(1).map_err(read)?;
            offsets[index] = u64::try_from(offset)
                .expect("invariant: scan offsets are stored from u64 file lengths");
        }
        Ok(offsets)
    }

    pub(super) fn record_scans(
        &self,
        engine: EngineId,
        logs: &[ScannedLog],
    ) -> Result<(), HistoryError> {
        let Some(first) = logs.first() else {
            return Ok(());
        };
        let failed = |path: &Path, source| HistoryError::RecordActivity {
            engine,
            path: path.to_owned(),
            source,
        };
        let mut connection = self.connection();
        let transaction = connection
            .transaction()
            .map_err(|source| failed(&first.path, source))?;
        for ScannedLog {
            path,
            offset,
            activity,
            readings,
        } in logs
        {
            let record = |source| failed(path, source);
            let mut insert = transaction
                .prepare_cached(include_str!("sql/insert_activity.sql"))
                .map_err(record)?;
            for row in activity {
                insert
                    .execute(params![
                        engine.as_str(),
                        row.id,
                        row.at,
                        row.model,
                        row.weight
                    ])
                    .map_err(record)?;
            }
            let mut insert = transaction
                .prepare_cached(include_str!("sql/insert_reading.sql"))
                .map_err(record)?;
            for KeyedReading { key, reading } in readings {
                insert
                    .execute(params![
                        engine.as_str(),
                        key.0,
                        reading.at,
                        reading.used_percent,
                        reading.resets_at
                    ])
                    .map_err(record)?;
            }
            transaction
                .prepare_cached(include_str!("sql/set_scanned_offset.sql"))
                .and_then(|mut update| {
                    update.execute(params![
                        path.to_string_lossy(),
                        i64::try_from(*offset)
                            .expect("invariant: log files are smaller than i64::MAX bytes")
                    ])
                })
                .map_err(record)?;
        }
        transaction
            .commit()
            .map_err(|source| failed(&first.path, source))
    }

    pub(super) fn forecast_input(
        &self,
        engine: EngineId,
        key: &WindowKey,
        window: forecast::Window,
        since: Timestamp,
        now: Timestamp,
    ) -> Result<forecast::Input, HistoryError> {
        let load = |source| HistoryError::LoadReadings { engine, source };
        let connection = self.connection();
        let mut query = connection
            .prepare_cached(include_str!("sql/readings.sql"))
            .map_err(load)?;
        let newest = query
            .query_map(params![engine.as_str(), key.0, since], |row| {
                Ok(Reading {
                    at: row.get(0)?,
                    used_percent: row.get(1)?,
                    resets_at: row.get(2)?,
                })
            })
            .map_err(load)?;
        forecast::input(window, newest, now).map_err(load)
    }

    pub(crate) fn hourly_activity(
        &self,
        engine: EngineId,
        scope: Option<&str>,
        since: Timestamp,
    ) -> Result<HourlyActivity, HistoryError> {
        let load = |source| HistoryError::LoadActivity { engine, source };
        let connection = self.connection();
        let mut query = connection
            .prepare_cached(include_str!("sql/hourly_activity.sql"))
            .map_err(load)?;
        query
            .query_map(params![engine.as_str(), since, scope], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
            })
            .and_then(Iterator::collect)
            .map_err(load)
    }

    pub(crate) fn prune(&self, now: Timestamp) -> Result<(), HistoryError> {
        let before = now - RETENTION;
        let prune = |source| HistoryError::Prune { before, source };
        let connection = self.connection();
        connection
            .execute(include_str!("sql/prune_readings.sql"), params![before])
            .map_err(prune)?;
        connection
            .execute(include_str!("sql/prune_activity.sql"), params![before])
            .map_err(prune)?;
        Ok(())
    }
}
