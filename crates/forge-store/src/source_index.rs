use crate::content::ContentError;
use crate::error::AtStep as _;
use crate::error::StorageError;
use artisan_api::{
    ContentId, ContentRef, SourceIndexFormat, SourceIndexHeader, SourceIndexQuery,
    SourceIndexRange, SourceLeafDescriptor,
};
use rusqlite::{Connection, OptionalExtension, params};
mod spool;

type Result<T, E = SourceIndexError> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum SourceIndexError {
    #[error("{source_id} is not a source identity")]
    InvalidIdentity { source_id: ContentId },
    #[error("a page of {limit} leaves is outside 1..64")]
    PageLimit { limit: u32 },
    #[error("leaf offset {offset} is past the {leaves} leaves of source {source_id}")]
    OffsetPastEnd {
        source_id: ContentId,
        offset: u64,
        leaves: u64,
    },
    #[error("the bytes of source {source_id} do not match its identity")]
    IdentityMismatch { source_id: ContentId },
    #[error("index the Markdown of source {source_id}")]
    Markdown {
        source_id: ContentId,
        #[source]
        source: artisan_markdown_index::BuildIndexError,
    },
    #[error("write the pending index of source {source_id} at leaf {ordinal}")]
    WriteIndex {
        source_id: ContentId,
        ordinal: u64,
        #[source]
        source: std::io::Error,
    },
    #[error("read the pending index of source {source_id} at leaf {ordinal}")]
    ReadIndex {
        source_id: ContentId,
        ordinal: u64,
        #[source]
        source: std::io::Error,
    },
    #[error("read the metadata for source {source_id} at byte {offset}")]
    ReadMetadata {
        source_id: ContentId,
        offset: u64,
        #[source]
        source: std::io::Error,
    },
    #[error("the derived index of source {source_id} would own itself")]
    SelfOwned { source_id: ContentId },
    #[error("the stored topology of source {source_id} has a gap")]
    TopologyGap { source_id: ContentId },
    #[error("the stored topology ordinals of source {source_id} are inconsistent")]
    TopologyOrdinals { source_id: ContentId },
    #[error(transparent)]
    Content(#[from] ContentError),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

const fn cache_version(format: SourceIndexFormat) -> u32 {
    match format {
        SourceIndexFormat::Markdown => 2,
        SourceIndexFormat::Literal => 1,
    }
}

pub(crate) enum IndexState<T> {
    Missing,
    Unindexed(ContentRef),
    Published(T),
}

impl<T> IndexState<T> {
    pub(crate) fn published(self) -> Option<T> {
        match self {
            Self::Published(value) => Some(value),
            Self::Missing | Self::Unindexed(_) => None,
        }
    }
}

fn index_state(
    conn: &Connection,
    id: &ContentId,
    format: SourceIndexFormat,
) -> Result<IndexState<SourceIndexHeader>> {
    if !id.is_valid() {
        return Err(SourceIndexError::InvalidIdentity {
            source_id: id.clone(),
        });
    }
    let step = "sources/index_header.sql";
    let state = conn
        .prepare_cached(include_str!("sql/sources/index_header.sql"))
        .at(step)?
        .query_row(
            params![id.as_str(), cache_version(format), format.as_str()],
            |row| {
                let source = ContentRef {
                    id: id.clone(),
                    bytes: row.get(0)?,
                    lines: row.get(1)?,
                };
                let Some(metadata) = row.get::<_, Option<String>>(2)? else {
                    return Ok(IndexState::Unindexed(source));
                };
                Ok(IndexState::Published(SourceIndexHeader {
                    format,
                    source,
                    metadata: ContentRef {
                        id: ContentId(metadata),
                        bytes: row.get(3)?,
                        lines: row.get(4)?,
                    },
                    version: artisan_api::SOURCE_INDEX_VERSION,
                    leaves: row.get(5)?,
                }))
            },
        )
        .optional()
        .at(step)?;
    Ok(state.unwrap_or(IndexState::Missing))
}

pub(crate) struct PreparedIndex {
    source: ContentRef,
    format: SourceIndexFormat,
    data: Box<spool::Records>,
}

pub(crate) enum Prepared {
    Missing,
    Indexed(SourceIndexRange),
    Built(PreparedIndex),
}

fn load_source(conn: &Connection, id: &ContentId) -> Result<Option<(ContentRef, String)>> {
    let step = "content/size.sql";
    let mut select = conn
        .prepare_cached(include_str!("sql/content/size.sql"))
        .at(step)?;
    let mut rows = select.query([id.as_str()]).at(step)?;
    let Some(row) = rows.next().at(step)? else {
        return Ok(None);
    };
    let source = ContentRef {
        id: id.clone(),
        bytes: row.get(0).at(step)?,
        lines: row.get(1).at(step)?,
    };
    let text = crate::content::source_text(conn, &source)?;
    Ok(Some((source, text)))
}

pub(crate) fn prepare(
    conn: &Connection,
    id: &ContentId,
    query: &SourceIndexQuery,
) -> Result<Prepared> {
    match range(conn, id, query)? {
        IndexState::Published(page) => return Ok(Prepared::Indexed(page)),
        IndexState::Missing => return Ok(Prepared::Missing),
        IndexState::Unindexed(_) => {}
    }
    let format = query.format;
    let Some((source, text)) = load_source(conn, id)? else {
        return Ok(Prepared::Missing);
    };
    if ContentRef::from_text(&text) != source {
        return Err(SourceIndexError::IdentityMismatch {
            source_id: id.clone(),
        });
    }
    let mut writer = spool::Writer::new(id);
    match format {
        SourceIndexFormat::Markdown => artisan_markdown_index::MarkdownIndex::visit_records(
            &text,
            |record| writer.append(&record),
            |source| SourceIndexError::Markdown {
                source_id: id.clone(),
                source,
            },
        )?,
        SourceIndexFormat::Literal => {
            let mut start = 0;
            for end in text
                .match_indices('\n')
                .map(|(i, _)| i + 1)
                .chain([text.len()])
            {
                writer.append(&artisan_markdown_index::LeafRecord::literal(start..end))?;
                start = end;
            }
        }
    }
    Ok(Prepared::Built(PreparedIndex {
        source,
        format,
        data: Box::new(writer.finish()?),
    }))
}
const LEAVES_PER_WRITE: u64 = 2048;

pub(crate) enum Staging {
    Published,
    Gone,
    Staged(PreparedIndex),
}

pub(crate) fn stage(conn: &Connection, mut prepared: PreparedIndex, batch: u64) -> Result<Staging> {
    match prepared.state(conn)? {
        IndexState::Published(_) => return Ok(Staging::Published),
        IndexState::Missing => return Ok(Staging::Gone),
        IndexState::Unindexed(_) => {}
    }
    let mut insert = conn
        .prepare_cached(include_str!("sql/sources/stage_leaf.sql"))
        .at("sources/stage_leaf.sql")?;
    let start = batch * LEAVES_PER_WRITE;
    for ordinal in start..(start + LEAVES_PER_WRITE).min(prepared.data.count()) {
        let leaf = prepared.data.next_leaf(&prepared.source.id, ordinal)?;
        insert
            .execute(params![
                prepared.source.id.as_str(),
                cache_version(prepared.format),
                leaf.ordinal,
                leaf.source_start,
                leaf.source_end,
                leaf.metadata_start,
                leaf.metadata_end,
                prepared.format.as_str()
            ])
            .at("sources/stage_leaf.sql")?;
    }
    Ok(Staging::Staged(prepared))
}

impl PreparedIndex {
    fn state(&self, conn: &Connection) -> Result<IndexState<SourceIndexHeader>> {
        let state = index_state(conn, &self.source.id, self.format)?;
        if let IndexState::Unindexed(source) = &state
            && source != &self.source
        {
            return Ok(IndexState::Missing);
        }
        Ok(state)
    }

    #[must_use]
    pub(crate) fn batches(&self) -> u64 {
        self.data.count().div_ceil(LEAVES_PER_WRITE)
    }
}

pub(crate) fn publish(
    conn: &crate::content::Stamped<'_>,
    mut prepared: PreparedIndex,
) -> Result<Option<SourceIndexHeader>> {
    match prepared.state(conn)? {
        IndexState::Published(header) => return Ok(Some(header)),
        IndexState::Missing => return Ok(None),
        IndexState::Unindexed(_) => {}
    }
    let count = prepared.data.count();
    let metadata_ref = prepared.data.publish(conn, &prepared.source.id)?;
    if metadata_ref.id == prepared.source.id {
        return Err(SourceIndexError::SelfOwned {
            source_id: prepared.source.id.clone(),
        });
    }
    conn.execute(
        include_str!("sql/content/insert_dependency.sql"),
        params![prepared.source.id.as_str(), metadata_ref.id.as_str()],
    )
    .at("content/insert_dependency.sql")?;
    conn.execute(
        include_str!("sql/sources/insert_index.sql"),
        params![
            prepared.source.id.as_str(),
            cache_version(prepared.format),
            metadata_ref.id.as_str(),
            count,
            prepared.format.as_str()
        ],
    )
    .at("sources/insert_index.sql")?;
    Ok(index_state(conn, &prepared.source.id, prepared.format)?.published())
}
pub(crate) fn range(
    conn: &Connection,
    id: &ContentId,
    query: &SourceIndexQuery,
) -> Result<IndexState<SourceIndexRange>> {
    let index = match index_state(conn, id, query.format)? {
        IndexState::Missing => return Ok(IndexState::Missing),
        IndexState::Unindexed(source) => return Ok(IndexState::Unindexed(source)),
        IndexState::Published(index) => index,
    };
    let limit = query.limit.unwrap_or(artisan_api::SOURCE_INDEX_PAGE_LEAVES);
    if !(1..=artisan_api::SOURCE_INDEX_PAGE_LEAVES).contains(&limit) {
        return Err(SourceIndexError::PageLimit { limit });
    }
    let start = query
        .offset
        .unwrap_or_else(|| index.leaves.saturating_sub(u64::from(limit)));
    if start > index.leaves {
        return Err(SourceIndexError::OffsetPastEnd {
            source_id: id.clone(),
            offset: start,
            leaves: index.leaves,
        });
    }
    let mut select = conn
        .prepare_cached(include_str!("sql/sources/leaves.sql"))
        .at("sources/leaves.sql")?;
    let leaves = select
        .query_map(
            params![
                id.as_str(),
                cache_version(query.format),
                start,
                limit,
                query.format.as_str()
            ],
            |row| {
                Ok(SourceLeafDescriptor {
                    ordinal: row.get(0)?,
                    source_start: row.get(1)?,
                    source_end: row.get(2)?,
                    metadata_start: row.get(3)?,
                    metadata_end: row.get(4)?,
                })
            },
        )
        .at("sources/leaves.sql")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .at("sources/leaves.sql")?;
    let end = start + leaves.len() as u64;
    if end != start.saturating_add(u64::from(limit)).min(index.leaves) {
        return Err(SourceIndexError::TopologyGap {
            source_id: id.clone(),
        });
    }
    if !leaves
        .iter()
        .enumerate()
        .all(|(n, leaf)| leaf.ordinal == start + n as u64)
    {
        return Err(SourceIndexError::TopologyOrdinals {
            source_id: id.clone(),
        });
    }
    Ok(IndexState::Published(SourceIndexRange {
        index,
        start,
        end,
        leaves,
    }))
}
