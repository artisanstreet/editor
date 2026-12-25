use super::DecodeError;
use std::sync::mpsc;
use tokio::sync::oneshot;

type Decoded = Result<Option<Vec<u8>>, DecodeError>;

pub(super) struct Worker {
    requests: mpsc::Sender<(Vec<u8>, oneshot::Sender<Decoded>)>,
}

pub(super) trait Machine: Sized {
    fn decode(&mut self, access_unit: &[u8]) -> Decoded;
}

impl Worker {
    pub(super) fn start<M: Machine>(
        build: impl FnOnce() -> Result<M, DecodeError> + Send + 'static,
    ) -> Result<Self, DecodeError> {
        let (requests, waiting) = mpsc::channel::<(Vec<u8>, oneshot::Sender<Decoded>)>();
        std::thread::Builder::new()
            .name("remote-desktop-video".to_owned())
            .spawn(move || {
                let mut machine = build().map_err(Some);
                for (access_unit, answer) in waiting {
                    let decoded = match &mut machine {
                        Ok(machine) => machine.decode(&access_unit),
                        Err(failure) => Err(failure.take().unwrap_or(DecodeError::Stopped)),
                    };
                    if answer.send(decoded).is_err() {
                        tracing::debug!("nobody waited for a decoded frame");
                    }
                }
            })
            .map_err(DecodeError::Thread)?;
        Ok(Self { requests })
    }

    pub(super) async fn decode(&self, access_unit: &[u8]) -> Decoded {
        let (answer, decoded) = oneshot::channel();
        self.requests
            .send((access_unit.to_vec(), answer))
            .map_err(|error| {
                tracing::debug!(%error, "the video decoder thread left");
                DecodeError::Stopped
            })?;
        decoded.await.map_err(|error| {
            tracing::debug!(%error, "the video decoder thread left");
            DecodeError::Stopped
        })?
    }
}
