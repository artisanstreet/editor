use crate::task::System;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader},
    sync::{mpsc, oneshot},
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Order<'a> {
    Call {
        id: u64,
        agent: &'a str,
        tool: &'a str,
        arguments: &'a Value,
    },
    Withdraw {
        id: u64,
    },
    Leave {
        agent: &'a str,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Report {
    Ready,
    Answer { id: u64, outcome: Answer },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Done {
        data: Value,
        picture: Option<String>,
    },
    Failed {
        code: Option<String>,
        text: String,
        data: Value,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum OpenDriverError {
    #[error("read the computer use helper's greeting")]
    Read(#[source] std::io::Error),
    #[error("the computer use helper ended before it was ready")]
    Ended,
    #[error("understand the computer use helper's greeting")]
    Decode(#[source] serde_json::Error),
    #[error("the computer use helper answered before it was asked")]
    Unexpected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the computer use helper stopped")]
pub struct Gone;

#[derive(Debug, Default)]
struct Pending {
    next: u64,
    waiting: HashMap<u64, oneshot::Sender<Answer>>,
}

#[derive(Debug)]
pub struct Driver {
    pending: Arc<Mutex<Pending>>,
    orders: mpsc::UnboundedSender<Vec<u8>>,
    ended: CancellationToken,
    system: System,
    _serving: AbortOnDropHandle<()>,
}

fn lock(pending: &Mutex<Pending>) -> MutexGuard<'_, Pending> {
    pending.lock().unwrap_or_else(PoisonError::into_inner)
}

fn line(order: &Order<'_>) -> Vec<u8> {
    let mut line =
        serde_json::to_vec(order).expect("invariant: an order for the helper always serializes");
    line.push(b'\n');
    line
}

async fn write(
    mut output: impl AsyncWrite + Unpin + Send,
    mut orders: mpsc::UnboundedReceiver<Vec<u8>>,
) -> std::io::Result<()> {
    while let Some(order) = orders.recv().await {
        output.write_all(&order).await?;
        output.flush().await?;
    }
    Ok(())
}

async fn read(
    mut lines: tokio::io::Lines<BufReader<impl AsyncRead + Unpin + Send>>,
    pending: &Mutex<Pending>,
) {
    loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(%error, "read from the computer use helper");
                return;
            }
        };
        match serde_json::from_str(&line) {
            Ok(Report::Ready) => {}
            Ok(Report::Answer { id, outcome }) => {
                let waiting = lock(pending).waiting.remove(&id);
                if waiting.is_none_or(|waiting| waiting.send(outcome).is_err()) {
                    tracing::debug!(id, "a computer action was abandoned before its answer");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "understand the computer use helper");
                return;
            }
        }
    }
}

struct Asked<'a> {
    driver: &'a Driver,
    id: u64,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if lock(&self.driver.pending)
            .waiting
            .remove(&self.id)
            .is_some()
        {
            self.driver.send(&Order::Withdraw { id: self.id });
        }
    }
}

impl Driver {
    pub async fn open(
        stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
        guard: impl Send + 'static,
    ) -> Result<Self, OpenDriverError> {
        Self::open_on(System::HERE, stream, guard).await
    }

    pub(crate) async fn open_on(
        system: System,
        stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
        guard: impl Send + 'static,
    ) -> Result<Self, OpenDriverError> {
        let (input, output) = tokio::io::split(stream);
        let mut lines = BufReader::new(input).lines();
        let greeting = lines
            .next_line()
            .await
            .map_err(OpenDriverError::Read)?
            .ok_or(OpenDriverError::Ended)?;
        match serde_json::from_str(&greeting).map_err(OpenDriverError::Decode)? {
            Report::Ready => {}
            Report::Answer { .. } => return Err(OpenDriverError::Unexpected),
        }
        let pending = Arc::new(Mutex::new(Pending::default()));
        let (orders, queue) = mpsc::unbounded_channel();
        let ended = CancellationToken::new();
        let serving = tokio::spawn({
            let (pending, ended) = (Arc::clone(&pending), ended.clone());
            async move {
                let ending = ended.drop_guard();
                tokio::select! {
                    () = read(lines, &pending) => {}
                    written = write(output, queue) => if let Err(error) = written {
                        tracing::warn!(%error, "write to the computer use helper");
                    }
                }
                drop(ending);
                lock(&pending).waiting.clear();
                drop(guard);
            }
        });
        Ok(Self {
            pending,
            orders,
            ended,
            system,
            _serving: AbortOnDropHandle::new(serving),
        })
    }

    pub(crate) const fn system(&self) -> System {
        self.system
    }

    pub(crate) fn running(&self) -> bool {
        !self.ended.is_cancelled()
    }

    fn send(&self, order: &Order<'_>) {
        if self.orders.send(line(order)).is_err() {
            tracing::debug!("the computer use helper stopped before an order");
        }
    }

    pub async fn call(&self, agent: &str, tool: &str, arguments: &Value) -> Result<Answer, Gone> {
        let (answer, answered) = oneshot::channel();
        let asked = {
            let mut pending = lock(&self.pending);
            if !self.running() {
                return Err(Gone);
            }
            let id = pending.next;
            pending.next = id
                .checked_add(1)
                .expect("invariant: computer actions fit in u64");
            pending.waiting.insert(id, answer);
            Asked { driver: self, id }
        };
        self.send(&Order::Call {
            id: asked.id,
            agent,
            tool,
            arguments,
        });
        match answered.await {
            Ok(answer) => Ok(answer),
            Err(oneshot::error::RecvError { .. }) => Err(Gone),
        }
    }

    pub(crate) fn leave(&self, agent: &str) {
        self.send(&Order::Leave { agent });
    }
}
