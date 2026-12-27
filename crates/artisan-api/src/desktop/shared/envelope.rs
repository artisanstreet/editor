use serde::{Deserialize, Serialize, de::DeserializeOwned};

const MAGIC: [u8; 4] = *b"ADSK";
const HEADER: usize = 12;
const MESSAGE_LIMIT: usize = 4 * 1024 * 1024;
const BLOB_LIMIT: usize = 64 * 1024 * 1024;
const BLOB_COUNT: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Blob(u32);

#[derive(Clone, PartialEq, Eq)]
pub struct Envelope<T> {
    pub message: T,
    blobs: Vec<Vec<u8>>,
}

impl<T: std::fmt::Debug> std::fmt::Debug for Envelope<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Envelope")
            .field("message", &self.message)
            .field("blobs", &self.blobs.len())
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    #[error("write the desktop message")]
    Message(#[source] serde_json::Error),
    #[error("the desktop message is {bytes} bytes, more than 4 MB")]
    MessageLength { bytes: usize },
    #[error("the desktop attachments are {bytes} bytes, more than 64 MB")]
    BlobLength { bytes: usize },
    #[error("the desktop message has {count} attachments, more than 8192")]
    BlobCount { count: usize },
}

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("the data is not a desktop message")]
    Magic,
    #[error("the desktop message ends early: expected {expected} bytes, received {actual}")]
    Truncated { expected: usize, actual: usize },
    #[error("the desktop message has {bytes} unexpected bytes at its end")]
    Trailing { bytes: usize },
    #[error("the desktop message is {bytes} bytes, more than 4 MB")]
    MessageLength { bytes: usize },
    #[error("the desktop attachments are {bytes} bytes, more than 64 MB")]
    BlobLength { bytes: usize },
    #[error("the desktop message has {count} attachments, more than 8192")]
    BlobCount { count: usize },
    #[error("read the desktop message")]
    Message(#[source] serde_json::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the desktop message refers to missing attachment {index} of {count}")]
pub struct MissingBlob {
    index: u32,
    count: usize,
}

struct Reader<'a> {
    rest: &'a [u8],
    read: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], DecodeError> {
        let (head, rest) = self
            .rest
            .split_at_checked(length)
            .ok_or(DecodeError::Truncated {
                expected: self.read + length,
                actual: self.read + self.rest.len(),
            })?;
        self.rest = rest;
        self.read += length;
        Ok(head)
    }

    fn length(&mut self) -> Result<usize, DecodeError> {
        let bytes = self
            .take(4)?
            .try_into()
            .expect("invariant: four bytes were taken");
        Ok(usize::try_from(u32::from_le_bytes(bytes))
            .expect("invariant: a u32 fits usize on supported targets"))
    }
}

fn word(length: usize) -> [u8; 4] {
    u32::try_from(length)
        .expect("invariant: limits keep desktop lengths within u32")
        .to_le_bytes()
}

fn append(blobs: &mut Vec<Vec<u8>>, bytes: Vec<u8>) -> Blob {
    let blob = Blob(u32::try_from(blobs.len()).expect("invariant: attachments are counted in u32"));
    blobs.push(bytes);
    blob
}

impl<T> Envelope<T> {
    pub const fn new(message: T) -> Self {
        Self {
            message,
            blobs: Vec::new(),
        }
    }

    pub fn build(write: impl FnOnce(&mut dyn FnMut(Vec<u8>) -> Blob) -> T) -> Self {
        let mut blobs = Vec::new();
        let message = write(&mut |bytes| append(&mut blobs, bytes));
        Self { message, blobs }
    }

    pub fn attach(&mut self, bytes: Vec<u8>) -> Blob {
        append(&mut self.blobs, bytes)
    }

    pub fn bytes(&self, blob: Blob) -> Result<&[u8], MissingBlob> {
        let index =
            usize::try_from(blob.0).expect("invariant: a u32 fits usize on supported targets");
        self.blobs.get(index).map(Vec::as_slice).ok_or(MissingBlob {
            index: blob.0,
            count: self.blobs.len(),
        })
    }

    #[must_use]
    pub fn split(self) -> (T, Envelope<()>) {
        (
            self.message,
            Envelope {
                message: (),
                blobs: self.blobs,
            },
        )
    }

    pub fn map<U>(self, change: impl FnOnce(T) -> U) -> Envelope<U> {
        Envelope {
            message: change(self.message),
            blobs: self.blobs,
        }
    }
}

impl<T: Serialize> Envelope<T> {
    pub fn encode(&self) -> Result<Vec<u8>, EncodeError> {
        let message = serde_json::to_vec(&self.message).map_err(EncodeError::Message)?;
        if message.len() > MESSAGE_LIMIT {
            return Err(EncodeError::MessageLength {
                bytes: message.len(),
            });
        }
        if self.blobs.len() > BLOB_COUNT {
            return Err(EncodeError::BlobCount {
                count: self.blobs.len(),
            });
        }
        let attached = self.blobs.iter().map(Vec::len).sum();
        if attached > BLOB_LIMIT {
            return Err(EncodeError::BlobLength { bytes: attached });
        }
        let mut wire = Vec::with_capacity(HEADER + self.blobs.len() * 4 + message.len() + attached);
        wire.extend(MAGIC);
        wire.extend(word(message.len()));
        wire.extend(word(self.blobs.len()));
        for blob in &self.blobs {
            wire.extend(word(blob.len()));
        }
        wire.extend(message);
        for blob in &self.blobs {
            wire.extend(blob);
        }
        Ok(wire)
    }
}

impl<T: DeserializeOwned> Envelope<T> {
    pub fn decode(wire: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader {
            rest: wire,
            read: 0,
        };
        if reader.take(4)? != MAGIC {
            return Err(DecodeError::Magic);
        }
        let message = reader.length()?;
        if message > MESSAGE_LIMIT {
            return Err(DecodeError::MessageLength { bytes: message });
        }
        let count = reader.length()?;
        if count > BLOB_COUNT {
            return Err(DecodeError::BlobCount { count });
        }
        let lengths = (0..count)
            .map(|_| reader.length())
            .collect::<Result<Vec<_>, _>>()?;
        let attached = lengths
            .iter()
            .fold(0_usize, |total, length| total.saturating_add(*length));
        if attached > BLOB_LIMIT {
            return Err(DecodeError::BlobLength { bytes: attached });
        }
        let message =
            serde_json::from_slice(reader.take(message)?).map_err(DecodeError::Message)?;
        let blobs = lengths
            .into_iter()
            .map(|length| reader.take(length).map(<[u8]>::to_vec))
            .collect::<Result<_, _>>()?;
        if !reader.rest.is_empty() {
            return Err(DecodeError::Trailing {
                bytes: reader.rest.len(),
            });
        }
        Ok(Self { message, blobs })
    }
}
