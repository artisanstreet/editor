use serde_json::Value;
use sha2::{Digest as _, Sha256};

#[derive(Default)]
struct FingerprintWriter {
    hash: Sha256,
    bytes: usize,
}

impl std::io::Write for FingerprintWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.hash.update(buf);
        self.bytes += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn measure(value: &Value) -> (String, usize) {
    let capacity = match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => 0,
        Value::String(_) | Value::Array(_) | Value::Object(_) => 128,
    };
    let mut digest = std::io::BufWriter::with_capacity(capacity, FingerprintWriter::default());
    serde_json::to_writer(&mut digest, value).expect("invariant: a JSON value serializes");
    let fingerprint = digest.into_inner().unwrap_or_else(|error| {
        unreachable!("invariant: in-memory digest accepts the buffered bytes: {error}")
    });
    (hex::encode(fingerprint.hash.finalize()), fingerprint.bytes)
}
