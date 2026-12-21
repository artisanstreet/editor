use artisan_api::{
    DeviceId,
    desktop::{Failure, Poll, Reply, Request},
};
use std::time::Duration;
use tokio::{
    sync::Mutex,
    time::{Instant, timeout},
};

const IDLE: Duration = Duration::from_secs(15);
const EXCHANGE: Duration = Duration::from_secs(10);

pub(crate) trait Backend: Sized + Send + 'static {
    fn open(owner: &DeviceId) -> Result<Self, Failure>;
    fn exchange(
        &mut self,
        owner: &DeviceId,
        poll: Poll,
    ) -> impl Future<Output = Result<Reply, Failure>> + Send;
    fn stop(self, owner: &DeviceId) -> impl Future<Output = ()> + Send;
}

pub(crate) struct Sessions<B>(Mutex<Option<Session<B>>>);

struct Session<B> {
    owner: DeviceId,
    id: String,
    sequence: u64,
    active: Instant,
    backend: B,
}

impl<B: Backend> Session<B> {
    fn new(owner: &DeviceId) -> Result<Self, Failure> {
        let mut token = [0; 32];
        getrandom::fill(&mut token).map_err(|error| {
            tracing::error!(%error, %owner, "issue desktop session");
            Failure::Capture
        })?;
        Ok(Self {
            owner: owner.clone(),
            id: hex::encode(token),
            sequence: 0,
            active: Instant::now(),
            backend: B::open(owner)?,
        })
    }

    fn accepts(&self, owner: &DeviceId, id: &str) -> bool {
        self.id == id && &self.owner == owner && self.active.elapsed() < IDLE
    }

    async fn stop(self) {
        self.backend.stop(&self.owner).await;
    }
}

impl<B: Backend> Sessions<B> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::const_new(None))
    }

    async fn expire(&self, id: String) {
        let mut deadline = Instant::now() + IDLE;
        loop {
            tokio::time::sleep_until(deadline).await;
            let mut slot = self.0.lock().await;
            deadline = match slot.as_ref() {
                Some(current) if current.id == id => current.active + IDLE,
                Some(_) | None => return,
            };
            if deadline <= Instant::now() {
                slot.take()
                    .expect("invariant: the idle viewer holds the session lock")
                    .stop()
                    .await;
                return;
            }
        }
    }

    pub(crate) async fn serve(
        &'static self,
        owner: &DeviceId,
        request: Request,
    ) -> Result<Reply, Failure> {
        let mut slot = self.0.lock().await;
        match request {
            Request::Open => {
                if slot.as_ref().is_some_and(|s| s.active.elapsed() < IDLE) {
                    return Err(Failure::Busy);
                }
                if let Some(stale) = slot.take() {
                    stale.stop().await;
                }
                let current = Session::new(owner)?;
                let id = current.id.clone();
                *slot = Some(current);
                tokio::spawn(self.expire(id.clone()));
                Ok(Reply::Opened(id))
            }
            Request::Close { session } => {
                slot.take_if(|s| s.accepts(owner, &session))
                    .ok_or(Failure::Expired)?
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
                    .take_if(|s| s.accepts(owner, &session) && s.sequence == sequence)
                    .ok_or(Failure::Expired)?;
                let response = match timeout(EXCHANGE, current.backend.exchange(owner, poll)).await
                {
                    Ok(reply) => reply,
                    Err(error) => {
                        tracing::warn!(%error,%owner,sequence,"screen capture timeout");
                        Err(Failure::Capture)
                    }
                };
                if matches!(
                    response,
                    Ok(Reply::Frame(_) | Reply::AwaitingApproval | Reply::ClipboardFailed(_))
                ) {
                    current.sequence = sequence
                        .checked_add(1)
                        .expect("invariant: desktop sequence fits in u64");
                    current.active = Instant::now();
                    *slot = Some(current);
                } else {
                    current.stop().await;
                }
                response
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/session.rs"]
mod tests;
