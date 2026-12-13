use artisan_api::{
    DeviceId,
    desktop::{Failure, Poll, Reply, Request},
};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
    sync::Mutex,
    time::{Instant, timeout},
};

static CURRENT: Mutex<Option<Session>> = Mutex::const_new(None);
const IDLE: Duration = Duration::from_secs(15);

struct Session {
    owner: DeviceId,
    id: String,
    sequence: u64,
    child: Child,
    output: BufReader<ChildStdout>,
    active: Instant,
}

#[derive(Debug, thiserror::Error)]
enum ExchangeError {
    #[error("exchange screen data with Artisan Screen")]
    Io(#[from] std::io::Error),
    #[error("decode Artisan Screen reply")]
    Decode(#[from] serde_json::Error),
}

impl Session {
    async fn stop(mut self) {
        drop(self.child.stdin.take());
        match timeout(Duration::from_secs(2), self.child.wait()).await {
            Ok(Ok(status)) if status.success() => {}
            Ok(Ok(status)) => {
                tracing::warn!(%status, owner = %self.owner, "Artisan Screen exited unexpectedly");
            }
            Ok(Err(error)) => tracing::warn!(%error,owner=%self.owner,"wait for Artisan Screen"),
            Err(error) => {
                tracing::warn!(%error, owner = %self.owner, "Artisan Screen did not release input in time");
            }
        }
    }

    async fn exchange(&mut self, poll: Poll) -> Result<Reply, ExchangeError> {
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

async fn expire(id: String) {
    let mut deadline = Instant::now() + IDLE;
    loop {
        tokio::time::sleep_until(deadline).await;
        let mut slot = CURRENT.lock().await;
        match slot.as_ref() {
            Some(session) if session.id == id => {
                deadline = session.active + IDLE;
                if deadline <= Instant::now() {
                    slot.take()
                        .expect("invariant: timeout holds the current desktop session lock")
                        .stop()
                        .await;
                    return;
                }
            }
            Some(_) | None => return,
        }
    }
}

pub(super) async fn serve(owner: DeviceId, request: Request) -> Result<Reply, Failure> {
    let mut slot = CURRENT.lock().await;
    match request {
        Request::Open => {
            if slot.as_ref().is_some_and(|s| s.active.elapsed() < IDLE) {
                return Err(Failure::Busy);
            }
            if let Some(stale) = slot.take() {
                stale.stop().await;
            }
            let path = dirs::home_dir()
                .ok_or(Failure::Disabled)?
                .join("Applications/Artisan Screen.app/Contents/MacOS/Artisan Screen");
            let mut child = Command::new(&path)
                .env_clear()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|error| {
                    tracing::warn!(%error, path=%path.display(),"start Artisan Screen");
                    Failure::Disabled
                })?;
            let output = BufReader::new(
                child
                    .stdout
                    .take()
                    .expect("invariant: screen helper has piped stdout"),
            );
            let mut token = [0; 32];
            getrandom::fill(&mut token).map_err(|error| {
                tracing::error!(%error,"issue desktop session");
                Failure::Capture
            })?;
            let id = hex::encode(token);
            *slot = Some(Session {
                owner,
                id: id.clone(),
                sequence: 0,
                child,
                output,
                active: Instant::now(),
            });
            tokio::spawn(expire(id.clone()));
            Ok(Reply::Opened(id))
        }
        Request::Close { session } => {
            if !slot
                .as_ref()
                .is_some_and(|s| s.owner == owner && s.id == session)
            {
                return Err(Failure::Expired);
            }
            slot.take()
                .expect("invariant: authenticated desktop owner holds the session lock")
                .stop()
                .await;
            Ok(Reply::Closed)
        }
        Request::Update {
            session,
            sequence,
            poll,
        } => {
            let mut current = slot
                .take_if(|s| {
                    s.owner == owner
                        && s.id == session
                        && s.sequence == sequence
                        && s.active.elapsed() < IDLE
                })
                .ok_or(Failure::Expired)?;
            let exchange = timeout(Duration::from_secs(10), current.exchange(poll)).await;
            let response = exchange.map_err(|error|{
                tracing::warn!(%error,%owner,sequence,"screen capture timeout");
                Failure::Capture
            })?.map_err(|error|{
                tracing::warn!(error=%diagnostics::chain(&error),%owner,sequence,"screen capture failed");
                Failure::Capture
            })?;
            if matches!(response, Reply::Frame(_)) {
                current.sequence += 1;
                current.active = Instant::now();
                *slot = Some(current);
            }
            Ok(response)
        }
    }
}
