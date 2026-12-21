use std::io::{ErrorKind, SeekFrom};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

#[derive(Debug, thiserror::Error)]
pub(super) enum ReadCostError {
    #[error("read Claude's cost history from {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("decode Claude's saved cost in {}", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(serde::Deserialize)]
struct CostState {
    #[serde(rename = "sessionId")]
    session: String,
    #[serde(rename = "totalCostUSD")]
    dollars: f64,
}

pub(super) async fn previous(path: &Path, session: &str) -> Result<Option<f64>, ReadCostError> {
    const LIMIT: u64 = 65_536;
    let read = |source| ReadCostError::Read {
        path: path.to_owned(),
        source,
    };
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(read(error)),
    };
    let offset = file
        .metadata()
        .await
        .map_err(read)?
        .len()
        .saturating_sub(LIMIT);
    file.seek(SeekFrom::Start(offset)).await.map_err(read)?;
    let mut tail = Vec::new();
    file.take(LIMIT)
        .read_to_end(&mut tail)
        .await
        .map_err(read)?;
    for line in tail.rsplit(|byte| *byte == b'\n') {
        if !line.starts_with(br#"{"type":"cost-state","#) {
            continue;
        }
        let cost: CostState =
            serde_json::from_slice(line).map_err(|source| ReadCostError::Decode {
                path: path.to_owned(),
                source,
            })?;
        if cost.session == session && cost.dollars.is_finite() && cost.dollars >= 0.0 {
            return Ok(Some(cost.dollars));
        }
    }
    Ok(None)
}
