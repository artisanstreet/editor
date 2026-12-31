use crate::Store;
use crate::error::AtStep as _;
use crate::error::{StorageError, operation_error};
use crate::read;
use crate::writer::{Tx, WriteFailure};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedSetting {
    pub name: String,
    pub fingerprint: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Standing {
    Applied(AppliedSetting),
    Removed,
    Waiting {
        entry: Option<String>,
        applied: Option<AppliedSetting>,
    },
}

impl std::fmt::Debug for Standing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Applied(_) => "Applied",
            Self::Removed => "Removed",
            Self::Waiting { .. } => "Waiting",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldSetting {
    pub revision: u32,
    pub standing: Standing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountSettings {
    pub cursor: Option<u32>,
    pub held: BTreeMap<String, HeldSetting>,
}

operation_error!(
    ReadAccountSettingsError(StorageError),
    "read what this computer holds of account {account}'s settings",
    account: String
);
operation_error!(
    HoldAccountSettingsError(StorageError),
    "record what this computer holds of account {account}'s settings",
    account: String
);
operation_error!(
    SetMapEntryError(WriteFailure),
    "change entry {entry} of setting {key}",
    key: String,
    entry: String
);

operation_error!(
    SetMapEntriesError(WriteFailure),
    "change {count} entries of setting {key}",
    key: String,
    count: usize
);

type MapChange = (String, Option<serde_json::Value>);

fn edit_map(
    tx: &mut Tx<'_>,
    key: &str,
    changes: impl AsRef<[MapChange]> + IntoIterator<Item = MapChange>,
) -> Result<(), WriteFailure> {
    let old = read::setting(tx, key)?;
    if let Some(serde_json::Value::Object(map)) = &old
        && changes
            .as_ref()
            .iter()
            .all(|(entry, value)| map.get(entry) == value.as_ref())
    {
        return Ok(());
    }
    tx.edit_object_setting_over(key, old, |map| {
        for (entry, value) in changes {
            match value {
                Some(value) => map.insert(entry, value),
                None => map.remove(&entry),
            };
        }
    })
}

fn cursor(conn: &Connection) -> Result<Option<(String, Option<u32>)>, StorageError> {
    conn.query_row(include_str!("sql/account_settings/cursor.sql"), [], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
    .optional()
    .at("account_settings/cursor.sql")
}

fn snapshot(conn: &Connection, account: &str) -> Result<AccountSettings, StorageError> {
    let step = "account_settings/held.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/account_settings/held.sql"))
        .at(step)?;
    let mut rows = statement.query([account]).at(step)?;
    let mut settings = AccountSettings::default();
    while let Some(row) = rows.next().at(step)? {
        match row.get(0).at(step)? {
            Some(key) => {
                let standing = read::json_column(row, 2)
                    .at(step)?
                    .map_err(StorageError::decode::<Standing>)?;
                settings.held.insert(
                    key,
                    HeldSetting {
                        revision: row.get(1).at(step)?,
                        standing,
                    },
                );
            }
            None => settings.cursor = row.get(1).at(step)?,
        }
    }
    Ok(settings)
}

fn hold(
    tx: &Tx<'_>,
    account: &str,
    changes: &BTreeMap<String, HeldSetting>,
    reached: Option<u32>,
) -> Result<(), StorageError> {
    let advance = match cursor(tx)? {
        Some((holder, known)) if holder == account => reached > known,
        Some(_) | None => {
            tx.execute(include_str!("sql/account_settings/clear.sql"), [])
                .at("account_settings/clear.sql")?;
            true
        }
    };
    if !changes.is_empty() {
        let step = "account_settings/hold.sql";
        let mut hold = tx
            .prepare_cached(include_str!("sql/account_settings/hold.sql"))
            .at(step)?;
        for (key, HeldSetting { revision, standing }) in changes {
            hold.execute(params![key, revision, read::to_body(standing)?])
                .at(step)?;
        }
    }
    if advance {
        tx.execute(
            include_str!("sql/account_settings/advance.sql"),
            params![account, reached],
        )
        .at("account_settings/advance.sql")?;
    }
    Ok(())
}

impl Store {
    pub async fn account_settings(
        &self,
        account: &str,
    ) -> Result<AccountSettings, ReadAccountSettingsError> {
        let wanted = account.to_owned();
        self.read(move |conn| snapshot(conn, &wanted))
            .await
            .map_err(|cause| ReadAccountSettingsError {
                account: account.to_owned(),
                cause: Box::new(cause),
            })
    }

    pub async fn hold_account_settings(
        &self,
        account: &str,
        changes: BTreeMap<String, HeldSetting>,
        reached: Option<u32>,
    ) -> Result<(), HoldAccountSettingsError> {
        let holder = account.to_owned();
        self.write(move |tx| hold(tx, &holder, &changes, reached))
            .await
            .map_err(|cause| HoldAccountSettingsError {
                account: account.to_owned(),
                cause: Box::new(cause),
            })
    }

    pub async fn set_map_entry(
        &self,
        key: &'static str,
        entry: String,
        value: Option<serde_json::Value>,
    ) -> Result<(), SetMapEntryError> {
        let changed = entry.clone();
        self.write(move |tx| edit_map(tx, key, [(entry, value)]))
            .await
            .map_err(|cause| SetMapEntryError {
                key: key.to_owned(),
                entry: changed,
                cause: Box::new(cause),
            })
    }

    pub async fn set_map_entries(
        &self,
        key: &'static str,
        changes: Vec<MapChange>,
    ) -> Result<(), SetMapEntriesError> {
        if changes.is_empty() {
            return Ok(());
        }
        let count = changes.len();
        let bytes = crate::encoded::len(&changes);
        self.write_carrying(bytes, move |tx| edit_map(tx, key, changes))
            .await
            .map_err(|cause| SetMapEntriesError {
                key: key.to_owned(),
                count,
                cause: Box::new(cause),
            })
    }
}
