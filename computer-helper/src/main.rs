mod driver;
#[cfg(any(target_os = "macos", windows, test))]
mod front;
#[cfg(target_os = "macos")]
mod keyboard;
#[cfg(target_os = "linux")]
mod linux;
mod standing;
mod wire;

use driver::{Agents, StartError};
use std::{collections::BTreeMap, process::ExitCode, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    sync::mpsc,
    task::AbortHandle,
    time::{sleep, timeout},
};
use wire::{Call, Order, Report};

const FINISH: Duration = Duration::from_millis(1500);
const CLOSE: Duration = Duration::from_secs(2);
const QUEUE: usize = 64;

#[derive(Debug, thiserror::Error)]
enum ServeError {
    #[error("refuse to start")]
    Unfit(#[from] standing::Unfit),
    #[error("start the computer driver")]
    Start(#[from] StartError),
    #[error("read an order")]
    Read(#[source] std::io::Error),
    #[error("understand an order")]
    Order(#[source] serde_json::Error),
    #[error("write a report")]
    Write(#[source] std::io::Error),
    #[error("action {id} was withdrawn but kept running, so this process ends to stop it")]
    Overran { id: u64 },
}

enum Settled {
    Call(u64),
    Overdue(u64),
}

async fn write(mut reports: mpsc::Receiver<Report>) -> Result<(), ServeError> {
    let mut output = tokio::io::stdout();
    while let Some(report) = reports.recv().await {
        let mut line =
            serde_json::to_vec(&report).expect("invariant: a report always serializes to JSON");
        line.push(b'\n');
        output.write_all(&line).await.map_err(ServeError::Write)?;
        output.flush().await.map_err(ServeError::Write)?;
    }
    Ok(())
}

fn begin(
    agents: &Agents,
    call: Call,
    reports: mpsc::Sender<Report>,
    settled: mpsc::Sender<Settled>,
) {
    let agent = agents.enter(&call.agent);
    tokio::spawn(async move {
        let id = call.id;
        let answer = driver::perform(agent, call).await;
        if reports.send(Report::Answer(answer)).await.is_err()
            || settled.send(Settled::Call(id)).await.is_err()
        {
            eprintln!("call {id} finished after the helper was asked to stop");
        }
    });
}

async fn obey(reports: mpsc::Sender<Report>) -> Result<(), ServeError> {
    standing::check()?;
    #[cfg(target_os = "linux")]
    tokio::task::spawn_blocking(linux::prepare)
        .await
        .expect("invariant: preparing the desktop does not panic");
    let agents = Arc::new(Agents::start()?);
    let (settle, mut settled) = mpsc::channel(QUEUE);
    let mut overdue: BTreeMap<u64, AbortHandle> = BTreeMap::new();
    let mut orders = BufReader::new(tokio::io::stdin()).lines();
    if reports.send(Report::Ready).await.is_err() {
        return Ok(());
    }
    loop {
        tokio::select! {
            line = orders.next_line() => {
                let Some(line) = line.map_err(ServeError::Read)? else {
                    if timeout(CLOSE, agents.close()).await.is_err() {
                        eprintln!("cua-driver did not close in time");
                        std::process::exit(1)
                    }
                    return Ok(());
                };
                match serde_json::from_str(&line).map_err(ServeError::Order)? {
                    Order::Call(call) => begin(&agents, call, reports.clone(), settle.clone()),
                    Order::Leave { agent } => agents.leave(&agent),
                    Order::Withdraw { id } => {
                        let settle = settle.clone();
                        let waiting = tokio::spawn(async move {
                            sleep(FINISH).await;
                            if settle.send(Settled::Overdue(id)).await.is_err() {
                                eprintln!("call {id} was withdrawn while the helper stopped");
                            }
                        });
                        overdue.insert(id, waiting.abort_handle());
                    }
                }
            }
            Some(event) = settled.recv() => match event {
                Settled::Call(id) => {
                    if let Some(waiting) = overdue.remove(&id) {
                        waiting.abort();
                    }
                }
                Settled::Overdue(id) => {
                    if overdue.remove(&id).is_some() {
                        return Err(ServeError::Overran { id });
                    }
                }
            },
        }
    }
}

fn chain(error: &dyn std::error::Error) -> String {
    std::iter::successors(Some(error), |error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

#[tokio::main]
async fn main() -> ExitCode {
    let (reports, queue) = mpsc::channel(QUEUE);
    let ended = tokio::select! {
        ended = obey(reports) => ended,
        ended = write(queue) => ended,
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", chain(&error));
            std::process::exit(1)
        }
    }
}
