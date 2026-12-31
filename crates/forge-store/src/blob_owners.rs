use crate::error::{AtStep as _, StorageError};
use artisan_api::{BlobHash, Item, ItemKind};
use rusqlite::{Connection, params};
use std::collections::HashSet;

type Result<T, E = StorageError> = std::result::Result<T, E>;

const fn images(kind: &ItemKind) -> &[BlobHash] {
    match kind {
        ItemKind::UserMessage { images, .. } => images.as_slice(),
        ItemKind::Image { blob, .. } => std::slice::from_ref(blob),
        ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => &[],
    }
}

pub(crate) fn own(conn: &Connection, item: &Item, previous: Option<&Item>) -> Result<()> {
    let owned = images(&item.kind);
    let before = previous.map_or(&[][..], |previous| images(&previous.kind));
    if owned == before {
        return Ok(());
    }
    if !before.is_empty() {
        conn.prepare_cached(include_str!("sql/blobs/disown_item.sql"))
            .at("blobs/disown_item.sql")?
            .execute([item.id.as_str()])
            .at("blobs/disown_item.sql")?;
    }
    own_images(conn, item)
}

pub(crate) fn own_images(conn: &Connection, item: &Item) -> Result<()> {
    let (batches, tail) = images(&item.kind).as_chunks::<8>();
    if !batches.is_empty() {
        let step = "blobs/own_batch.sql";
        let mut insert = conn
            .prepare_cached(include_str!("sql/blobs/own_batch.sql"))
            .at(step)?;
        for batch in batches {
            let values =
                std::iter::once(item.id.as_str()).chain(batch.iter().map(BlobHash::as_str));
            insert
                .execute(rusqlite::params_from_iter(values))
                .at(step)?;
        }
    }
    if !tail.is_empty() {
        let step = "blobs/own_by_item.sql";
        let mut insert = conn
            .prepare_cached(include_str!("sql/blobs/own_by_item.sql"))
            .at(step)?;
        for hash in tail {
            insert
                .execute(params![item.id.as_str(), hash.as_str()])
                .at(step)?;
        }
    }
    Ok(())
}

pub(crate) fn protect_owned(conn: &Connection, protected: &mut HashSet<String>) -> Result<()> {
    let step = "blobs/owned.sql";
    let mut statement = conn
        .prepare_cached(include_str!("sql/blobs/owned.sql"))
        .at(step)?;
    let hashes = statement
        .query_map([], |row| row.get(0).map(BlobHash))
        .at(step)?;
    for hash in hashes {
        let hash = hash.at(step)?;
        if hash.is_valid() {
            protected.insert(hash.0);
        }
    }
    Ok(())
}
