use super::{Result, SourceIndexError};
use crate::content::{self, CHUNK_BYTES, Stamped};
use artisan_api::{ContentId, ContentRef, SourceLeafDescriptor};
use artisan_markdown_index::LeafRecord;
use sha2::{Digest as _, Sha256};
use std::io::{self, BufRead as _, BufReader, BufWriter, Read as _, Seek as _, Write as _};
use tempfile::{SpooledTempFile, spooled_tempfile};

type Output = BufWriter<SpooledTempFile>;

pub(super) struct Writer<'a> {
    source: &'a ContentId,
    digest: Sha256,
    metadata: Output,
    descriptors: Output,
    count: u64,
    bytes: u64,
}

impl<'a> Writer<'a> {
    pub(super) fn new(source: &'a ContentId) -> Self {
        let output = || BufWriter::with_capacity(CHUNK_BYTES, spooled_tempfile(CHUNK_BYTES));
        Self {
            source,
            digest: Sha256::new(),
            metadata: output(),
            descriptors: output(),
            count: 0,
            bytes: 0,
        }
    }

    pub(super) fn append(&mut self, record: &LeafRecord) -> Result<()> {
        let mut json = crate::read::to_body(record)?;
        let range = record.leaf.source_range();
        let descriptor = SourceLeafDescriptor {
            ordinal: self.count,
            source_start: range.start as u64,
            source_end: range.end as u64,
            metadata_start: self.bytes,
            metadata_end: self.bytes + json.len() as u64,
        };
        json.push('\n');
        let mut line = crate::read::to_body(&descriptor)?;
        line.push('\n');
        self.descriptors
            .write_all(line.as_bytes())
            .and_then(|()| self.metadata.write_all(json.as_bytes()))
            .map_err(|source| SourceIndexError::WriteIndex {
                source_id: self.source.clone(),
                ordinal: self.count,
                source,
            })?;
        self.digest.update(json.as_bytes());
        self.bytes += json.len() as u64;
        self.count += 1;
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Records> {
        let read_back = |output: Output| {
            output
                .into_inner()
                .map_err(io::IntoInnerError::into_error)
                .and_then(|mut file| {
                    file.rewind()?;
                    Ok(file)
                })
                .map_err(|source| SourceIndexError::WriteIndex {
                    source_id: self.source.clone(),
                    ordinal: self.count,
                    source,
                })
        };
        Ok(Records {
            reference: ContentRef {
                id: ContentId(hex::encode(self.digest.finalize())),
                bytes: self.bytes,
                lines: self.count + 1,
            },
            metadata: read_back(self.metadata)?,
            descriptors: BufReader::new(read_back(self.descriptors)?),
            line: String::new(),
        })
    }
}

pub(super) struct Records {
    reference: ContentRef,
    metadata: SpooledTempFile,
    descriptors: BufReader<SpooledTempFile>,
    line: String,
}

impl Records {
    pub(super) const fn count(&self) -> u64 {
        self.reference.lines - 1
    }

    pub(super) fn next_leaf(
        &mut self,
        id: &ContentId,
        ordinal: u64,
    ) -> Result<SourceLeafDescriptor> {
        self.line.clear();
        self.descriptors
            .read_line(&mut self.line)
            .map_err(|source| SourceIndexError::ReadIndex {
                source_id: id.clone(),
                ordinal,
                source,
            })?;
        let leaf: SourceLeafDescriptor = crate::read::from_body(&self.line)?;
        if leaf.ordinal != ordinal {
            return Err(SourceIndexError::TopologyOrdinals {
                source_id: id.clone(),
            });
        }
        Ok(leaf)
    }

    pub(super) fn publish(&mut self, conn: &Stamped<'_>, id: &ContentId) -> Result<&ContentRef> {
        let Some(mut chunks) = content::begin_source(conn, &self.reference)? else {
            return Ok(&self.reference);
        };
        let mut buffer = vec![0; CHUNK_BYTES];
        let mut offset = 0;
        let mut carry = 0;
        while offset < self.reference.bytes {
            let size = content::to_usize((self.reference.bytes - offset).min(CHUNK_BYTES as u64));
            let failed = |source| SourceIndexError::ReadMetadata {
                source_id: id.clone(),
                offset,
                source,
            };
            self.metadata
                .read_exact(&mut buffer[carry..size])
                .map_err(failed)?;
            let text = match std::str::from_utf8(&buffer[..size]) {
                Ok(text) => text,
                Err(error) if error.error_len().is_none() && size == CHUNK_BYTES => {
                    std::str::from_utf8(&buffer[..error.valid_up_to()])
                        .expect("invariant: the verified prefix ends on a UTF-8 boundary")
                }
                Err(error) => {
                    return Err(failed(io::Error::new(io::ErrorKind::InvalidData, error)));
                }
            };
            chunks.append(text)?;
            let written = text.len();
            offset += written as u64;
            carry = size - written;
            buffer.copy_within(written..size, 0);
        }
        Ok(&self.reference)
    }
}
