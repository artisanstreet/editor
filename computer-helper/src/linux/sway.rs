use std::{
    io::{self, Read as _, Write as _},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

const PATIENCE: Duration = Duration::from_millis(800);
const MAGIC: &[u8; 6] = b"i3-ipc";
const GET_TREE: u32 = 4;
const HEADER: usize = 14;
const LIMIT: u32 = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum SwayError {
    #[error("find Sway's socket")]
    Nowhere,
    #[error("talk to Sway at {path}")]
    Talk {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

pub(super) fn tree() -> Result<Vec<u8>, SwayError> {
    let path = PathBuf::from(std::env::var_os("SWAYSOCK").ok_or(SwayError::Nowhere)?);
    let exchange = || {
        let mut stream = UnixStream::connect(&path)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let mut request = MAGIC.to_vec();
        request.extend(0_u32.to_ne_bytes());
        request.extend(GET_TREE.to_ne_bytes());
        stream.write_all(&request)?;
        let mut header = [0; HEADER];
        stream.read_exact(&mut header)?;
        let length = u32::from_ne_bytes([header[6], header[7], header[8], header[9]]);
        if !header.starts_with(MAGIC) || length > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut answer = Vec::new();
        stream.take(u64::from(length)).read_to_end(&mut answer)?;
        Ok(answer)
    };
    exchange().map_err(|source| SwayError::Talk {
        path: path.clone(),
        source,
    })
}
