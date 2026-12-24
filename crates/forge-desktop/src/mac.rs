use artisan_api::{
    DeviceId,
    desktop::{Failure, Poll, Reply, Support},
};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
    time::timeout,
};

fn helper_path() -> Option<std::path::PathBuf> {
    std::env::home_dir()
        .map(|home| home.join("Applications/Artisan Screen.app/Contents/MacOS/Artisan Screen"))
}

pub(crate) async fn support() -> Support {
    match helper_path() {
        Some(path) => mac_support(&path).await,
        None => Support::Unreported,
    }
}

async fn mac_support(path: &std::path::Path) -> Support {
    match tokio::fs::metadata(path).await {
        Ok(metadata) if metadata.is_file() => Support::Mac,
        Ok(_) => Support::MacSetupRequired,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Support::MacSetupRequired,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = diagnostics::chain(&error), "check Artisan Screen installation");
            Support::Unreported
        }
    }
}

pub(crate) struct Host {
    child: Child,
    output: BufReader<ChildStdout>,
}

#[derive(Debug, thiserror::Error)]
enum ExchangeError {
    #[error("exchange screen data with Artisan Screen")]
    Io(#[from] std::io::Error),
    #[error("decode Artisan Screen reply")]
    Decode(#[from] serde_json::Error),
}

impl Host {
    async fn frame(&mut self, poll: Poll) -> Result<Reply, ExchangeError> {
        let mut data = serde_json::to_vec(&poll)?;
        data.push(b'\n');
        self.child
            .stdin
            .as_mut()
            .expect("invariant: screen helper has piped stdin")
            .write_all(&data)
            .await?;
        let mut line = Vec::new();
        self.output.read_until(b'\n', &mut line).await?;
        Ok(serde_json::from_slice(&line)?)
    }
}

impl crate::session::Backend for Host {
    fn open(owner: &DeviceId) -> Result<Self, Failure> {
        let path = helper_path().ok_or(Failure::Disabled)?;
        let mut child = Command::new(&path)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                tracing::warn!(%error, %owner, path=%path.display(),"start Artisan Screen");
                Failure::Disabled
            })?;
        let output = BufReader::new(
            child
                .stdout
                .take()
                .expect("invariant: screen helper has piped stdout"),
        );
        Ok(Self { child, output })
    }

    async fn exchange(&mut self, owner: &DeviceId, poll: Poll) -> Result<Reply, Failure> {
        self.frame(poll).await.map_err(|error| {
            tracing::warn!(error = %diagnostics::chain(&error), %owner, "exchange desktop data");
            Failure::Capture
        })
    }

    async fn stop(mut self, owner: &DeviceId) {
        drop(self.child.stdin.take());
        match timeout(Duration::from_secs(2), self.child.wait()).await {
            Ok(Ok(status)) if status.success() => {}
            Ok(Ok(status)) => {
                tracing::warn!(%status, %owner, "Artisan Screen exited unexpectedly");
            }
            Ok(Err(error)) => tracing::warn!(%error,%owner,"wait for Artisan Screen"),
            Err(error) => {
                tracing::warn!(%error, %owner, "Artisan Screen did not release input in time");
            }
        }
    }
}
#[cfg(test)]
#[path = "../tests/mac.rs"]
mod tests;
