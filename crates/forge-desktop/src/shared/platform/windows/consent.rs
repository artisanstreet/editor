use super::{
    desktop,
    window::{Answer, Window, WindowError, pump},
};
use crate::shared::platform::{Consent, Decision};
use artisan_api::desktop::shared::EntryFailure;
use std::{
    future::ready,
    sync::mpsc::{Receiver, Sender, TryRecvError, channel},
};
use tokio::sync::{
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    oneshot,
};

type Reply = oneshot::Sender<Result<Decision, EntryFailure>>;

enum Wish {
    Ask { name: String, reply: Reply },
    Show { viewers: usize },
}

struct Front {
    question: Option<(Window, Reply)>,
    sign: Option<Window>,
    stopped: UnboundedSender<()>,
}

fn closed(error: &WindowError) -> EntryFailure {
    tracing::warn!(error = %diagnostics::chain(error), "ask the person at the computer");
    EntryFailure::HelperFailed
}

fn tell(reply: Reply, decision: Result<Decision, EntryFailure>) {
    if reply.send(decision).is_err() {
        tracing::debug!("the viewer left before the prompt was answered");
    }
}

impl Front {
    fn grant(&mut self, wish: Wish) {
        match wish {
            Wish::Ask { name, reply } => match Window::question(&name) {
                Ok(window) => self.question = Some((window, reply)),
                Err(error) => tell(reply, Err(closed(&error))),
            },
            Wish::Show { viewers: 0 } => self.sign = None,
            Wish::Show { .. } => {
                if self.sign.is_some() {
                    return;
                }
                match Window::sign() {
                    Ok(window) => self.sign = Some(window),
                    Err(error) => {
                        tracing::error!(error = %diagnostics::chain(&error), "show that this computer is shared");
                        self.stop();
                    }
                }
            }
        }
    }

    fn stop(&self) {
        if self.stopped.send(()).is_err() {
            tracing::debug!("sharing already ended");
        }
    }

    fn check(&mut self) {
        if self
            .question
            .as_ref()
            .is_some_and(|(_, reply)| reply.is_closed())
        {
            self.question = None;
        }
        let answer = self.question.as_ref().map(|(window, _)| window.answer());
        let decision = match answer {
            Some(Answer::Yes) => Some(Decision::Allow),
            Some(Answer::No) => Some(Decision::Decline),
            Some(Answer::Waiting) | None => None,
        };
        if let Some(decision) = decision
            && let Some((window, reply)) = self.question.take()
        {
            drop(window);
            tell(reply, Ok(decision));
        }
        let stopped = self
            .sign
            .as_ref()
            .is_some_and(|sign| sign.answer() != Answer::Waiting);
        if stopped {
            self.sign = None;
            self.stop();
        }
    }

    fn serve(&mut self, wishes: &Receiver<Wish>) {
        loop {
            if self.question.is_none() && self.sign.is_none() {
                match wishes.recv() {
                    Ok(wish) => self.grant(wish),
                    Err(_closed) => return,
                }
            }
            loop {
                match wishes.try_recv() {
                    Ok(wish) => self.grant(wish),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            let windows: Vec<&Window> = self
                .question
                .iter()
                .map(|(window, _)| window)
                .chain(&self.sign)
                .collect();
            if let Err(error) = pump(&windows) {
                tracing::error!(error = %diagnostics::chain(&error), "listen to the person at the computer");
                self.stop();
                return;
            }
            self.check();
        }
    }
}

#[derive(Debug)]
pub struct DesktopConsent {
    wishes: Sender<Wish>,
    stopped: UnboundedReceiver<()>,
}

impl DesktopConsent {
    pub(super) fn open() -> Result<Self, std::io::Error> {
        let (wishes, asked) = channel();
        let (stop, stopped) = unbounded_channel();
        std::thread::Builder::new()
            .name("desktop-consent".to_owned())
            .spawn(move || {
                desktop::measure_in_pixels();
                Front {
                    question: None,
                    sign: None,
                    stopped: stop,
                }
                .serve(&asked);
            })?;
        Ok(Self { wishes, stopped })
    }

    fn wish(&self, wish: Wish) -> bool {
        self.wishes.send(wish).is_ok()
    }
}

impl Consent for DesktopConsent {
    async fn ask(&mut self, name: &str) -> Result<Decision, EntryFailure> {
        let (reply, answer) = oneshot::channel();
        let asked = self.wish(Wish::Ask {
            name: name.to_owned(),
            reply,
        });
        if !asked {
            return Err(EntryFailure::HelperFailed);
        }
        match answer.await {
            Ok(decision) => decision,
            Err(error) => {
                tracing::warn!(%error, "the prompt closed without an answer");
                Err(EntryFailure::HelperFailed)
            }
        }
    }

    fn show_sharing(&mut self, viewers: usize) -> impl Future<Output = ()> + Send {
        if !self.wish(Wish::Show { viewers }) {
            tracing::warn!(viewers, "nothing can show that this computer is shared");
        }
        ready(())
    }

    async fn stopped(&mut self) {
        if self.stopped.recv().await.is_none() {
            std::future::pending::<()>().await;
        }
    }
}
