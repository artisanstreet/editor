use crate::endpoint::Endpoint;
use crate::relay_client::Carrier;
#[cfg(not(target_arch = "wasm32"))]
use futures::StreamExt as _;
#[cfg(not(target_arch = "wasm32"))]
use futures::stream::FuturesUnordered;
use std::future::Future;
use std::time::Duration;

const DIRECT_STAGGER: Duration = Duration::from_millis(250);
const RELAY_AFTER: Duration = Duration::from_millis(1_500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    carrier: Carrier,
    after: Duration,
}

#[derive(Debug)]
pub struct Failed<E> {
    carrier: Carrier,
    error: E,
}

impl<E> Failed<E> {
    #[must_use]
    pub const fn error(&self) -> &E {
        &self.error
    }
}

#[derive(Debug)]
pub struct Unreached<E> {
    pub machine: String,
    pub failures: Vec<Failed<E>>,
}

impl<E: std::error::Error> std::fmt::Display for Unreached<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no path reached machine {}", self.machine)?;
        for failed in &self.failures {
            write!(f, "; {}: {}", failed.carrier, failed.error)?;
            let mut source = failed.error.source();
            while let Some(cause) = source {
                write!(f, ": {cause}")?;
                source = cause.source();
            }
        }
        Ok(())
    }
}

impl<E: std::error::Error> std::error::Error for Unreached<E> {}

#[must_use]
pub fn ladder(endpoints: &[Endpoint], relay_base_url: Option<&str>) -> Vec<Attempt> {
    let mut direct = endpoints.to_vec();
    direct.sort();
    direct.dedup();
    let relay_after = if direct.is_empty() {
        Duration::ZERO
    } else {
        RELAY_AFTER
    };
    let mut attempts: Vec<Attempt> = (0_u32..)
        .zip(direct)
        .map(|(rung, endpoint)| Attempt {
            carrier: Carrier::Direct { endpoint },
            after: DIRECT_STAGGER * rung,
        })
        .chain(relay_base_url.map(|base_url| Attempt {
            carrier: Carrier::Relay {
                base_url: base_url.to_owned(),
            },
            after: relay_after,
        }))
        .collect();
    attempts.sort_by_key(|attempt| attempt.after);
    attempts
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn race<T, E, F, Fut>(
    attempts: Vec<Attempt>,
    mut dial: F,
) -> Result<(Carrier, T), Vec<Failed<E>>>
where
    F: FnMut(Carrier) -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let start = tokio::time::Instant::now();
    let mut pending = attempts.into_iter().peekable();
    let mut running = FuturesUnordered::new();
    let mut failures = Vec::new();
    loop {
        let next_at = pending.peek().map(|attempt| start + attempt.after);
        let due = next_at.is_some_and(|at| at <= tokio::time::Instant::now());
        match pending.next_if(|_| running.is_empty() || due) {
            Some(attempt) => {
                let carrier = attempt.carrier.clone();
                let dialing = dial(attempt.carrier);
                running.push(async move { (carrier, dialing.await) });
                continue;
            }
            None if running.is_empty() => return Err(failures),
            None => {}
        }
        tokio::select! {
            Some((carrier, result)) = running.next() => match result {
                Ok(connected) => return Ok((carrier, connected)),
                Err(error) => failures.push(Failed { carrier, error }),
            },
            () = sleep_until(next_at) => {}
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(target_arch = "wasm32")]
pub async fn race<T, E, F, Fut>(
    attempts: Vec<Attempt>,
    mut dial: F,
) -> Result<(Carrier, T), Vec<Failed<E>>>
where
    F: FnMut(Carrier) -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let mut failures = Vec::new();
    for attempt in attempts {
        match dial(attempt.carrier.clone()).await {
            Ok(connected) => return Ok((attempt.carrier, connected)),
            Err(error) => failures.push(Failed {
                carrier: attempt.carrier,
                error,
            }),
        }
    }
    Err(failures)
}

#[cfg(test)]
#[path = "../tests/account/connector.rs"]
mod tests;
