struct ByteCount(usize);

impl std::io::Write for ByteCount {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn try_len<T: serde::Serialize + ?Sized>(value: &T) -> serde_json::Result<usize> {
    let mut count = ByteCount(0);
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}

pub(crate) fn len(value: &impl serde::Serialize) -> usize {
    match try_len(value) {
        Ok(bytes) => bytes,
        Err(_unserializable) => usize::MAX,
    }
}
