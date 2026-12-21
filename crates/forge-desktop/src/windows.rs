mod capture;
mod clipboard;
mod desktop;
mod input;
mod prompt;

use crate::{
    controls::{Action, Controls},
    frame::Size,
    interactive::{Platform, Update},
};
use artisan_api::{
    DeviceId,
    desktop::{Failure, Input, Support},
};
use prompt::{Decision, Prompt};
use std::{sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};

pub(super) fn support() -> Support {
    match desktop::active() {
        Ok(()) => Support::Windows,
        Err(error) => {
            tracing::debug!(
                error = %diagnostics::chain(&error),
                "Windows desktop unavailable"
            );
            Support::Unsupported
        }
    }
}

enum Command {
    Poll {
        capture: bool,
        input: Vec<Input>,
        reply: oneshot::Sender<Result<Update, Failure>>,
    },
    Stop,
}

pub(super) struct Host {
    owner: DeviceId,
    commands: mpsc::Sender<Command>,
}

struct Session {
    owner: DeviceId,
    indicator: Prompt,
    display: capture::Capture,
    controls: Controls,
    input: input::Input,
}

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("open the interactive Windows desktop")]
    Desktop(#[from] desktop::Error),
    #[error("ask for local approval")]
    Prompt(#[from] prompt::Error),
    #[error("screen sharing was declined or the viewer disconnected")]
    Declined,
    #[error("capture the main display")]
    Capture(#[from] capture::Error),
    #[error("validate remote input")]
    Events(#[from] crate::controls::InputError),
    #[error("send remote input")]
    Input(#[from] input::Error),
}

impl Error {
    fn report(&self, owner: &DeviceId) -> Failure {
        tracing::info!(%owner, error = %diagnostics::chain(self), "Windows desktop sharing");
        match self {
            Self::Declined => Failure::Declined,
            Self::Desktop(_) | Self::Prompt(_) => Failure::DesktopUnavailable,
            Self::Capture(_) => Failure::Capture,
            Self::Input(_) | Self::Events(_) => Failure::Input,
        }
    }
}

impl Session {
    fn request(
        owner: &DeviceId,
        approval: &oneshot::Sender<Result<(), Failure>>,
    ) -> Result<Self, Error> {
        desktop::scale()?;
        desktop::active()?;
        let prompt = Prompt::request(owner)?;
        loop {
            if approval.is_closed() {
                return Err(Error::Declined);
            }
            desktop::active()?;
            match prompt.messages(100)? {
                Decision::Allow => break,
                Decision::Stop => return Err(Error::Declined),
                Decision::Waiting => {}
            }
        }
        drop(prompt);
        desktop::active()?;
        let indicator = Prompt::indicator()?;
        let display = capture::Capture::new(capture::size()?)?;
        Ok(Self {
            owner: owner.clone(),
            indicator,
            display,
            controls: Controls::default(),
            input: input::Input::default(),
        })
    }

    fn active(&self, wait: u32) -> Result<(), Error> {
        match self.indicator.messages(wait)? {
            Decision::Waiting => Ok(desktop::active()?),
            Decision::Stop | Decision::Allow => Err(Error::Declined),
        }
    }

    fn action(
        &mut self,
        action: Action,
        size: Size,
        content: &mut Option<String>,
    ) -> Result<Result<(), clipboard::Error>, Error> {
        self.active(0)?;
        let window = self.indicator.window();
        match action {
            Action::Read => Ok(clipboard::read(window).map(|text| *content = Some(text))),
            Action::Write(text) => Ok(clipboard::write(window, &text)),
            action @ (Action::Move(..)
            | Action::Key(..)
            | Action::Button(..)
            | Action::Wheel(..)
            | Action::Text(_)) => {
                self.input.apply(size, action)?;
                Ok(Ok(()))
            }
        }
    }

    fn update(&mut self, capture: bool, input: Vec<Input>) -> Result<Update, Error> {
        let size = capture::size()?;
        let mut content = None;
        let mut error = None;
        for action in self.controls.translate(size, input)? {
            if let Err(failure) = self.action(action, size, &mut content)? {
                tracing::info!(
                    owner = %self.owner,
                    error = %diagnostics::chain(&failure),
                    "transfer Windows clipboard text"
                );
                error = Some(failure.failure());
            }
        }
        if let Some(error) = error {
            return Ok(Update::ClipboardFailed(error));
        }
        if !capture {
            return Ok(Update::Input(size, content));
        }
        self.active(0)?;
        let surface = self.display.update(size)?;
        self.active(0)?;
        Ok(Update::Image(Arc::new(surface), content))
    }

    fn run(&mut self, mut commands: mpsc::Receiver<Command>) {
        loop {
            if let Err(error) = self.active(8) {
                tracing::info!(
                    owner = %self.owner,
                    error = %diagnostics::chain(&error),
                    "stop Windows desktop sharing"
                );
                break;
            }
            match commands.try_recv() {
                Ok(Command::Poll {
                    capture,
                    input,
                    reply,
                }) => {
                    if reply.is_closed() {
                        break;
                    }
                    let result = self
                        .update(capture, input)
                        .map_err(|error| error.report(&self.owner));
                    let stop = result.is_err();
                    if reply.send(result).is_err() || stop {
                        break;
                    }
                }
                Ok(Command::Stop) | Err(mpsc::error::TryRecvError::Disconnected) => break,
                Err(mpsc::error::TryRecvError::Empty) => {}
            }
        }
    }
}

fn serve(
    owner: &DeviceId,
    approval: oneshot::Sender<Result<(), Failure>>,
    commands: mpsc::Receiver<Command>,
) {
    match Session::request(owner, &approval) {
        Ok(mut session) => {
            if approval.send(Ok(())).is_err() {
                tracing::debug!(%owner, "the viewer left before approval");
            } else {
                session.run(commands);
            }
        }
        Err(error) => {
            if approval.send(Err(error.report(owner))).is_err() {
                tracing::debug!(%owner, "the viewer cancelled the prompt");
            }
        }
    }
}

impl Platform for Host {
    async fn approve(owner: DeviceId) -> Result<Self, Failure> {
        let (send, receive) = oneshot::channel();
        let (commands, worker) = mpsc::channel(1);
        let viewer = owner.clone();
        std::thread::Builder::new()
            .name("desktop-sharing".to_owned())
            .spawn(move || serve(&viewer, send, worker))
            .map_err(|error| {
                tracing::error!(%owner, %error, "start the Windows desktop thread");
                Failure::DesktopUnavailable
            })?;
        receive.await.map_err(|error| {
            tracing::error!(%owner, %error, "receive Windows desktop approval");
            Failure::DesktopUnavailable
        })??;
        Ok(Self { owner, commands })
    }

    fn active(&mut self) -> Result<(), Failure> {
        if self.commands.is_closed() {
            Err(Failure::Declined)
        } else {
            Ok(())
        }
    }

    async fn update(&mut self, capture: bool, input: Vec<Input>) -> Result<Update, Failure> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(Command::Poll {
                capture,
                input,
                reply,
            })
            .await
            .map_err(|error| {
                tracing::info!(owner = %self.owner, %error, "Windows desktop sharing ended");
                Failure::Declined
            })?;
        receive.await.map_err(|error| {
            tracing::info!(owner = %self.owner, %error, "Windows desktop disconnected");
            Failure::Declined
        })?
    }

    async fn stop(self) {
        let shutdown = async {
            match self.commands.send(Command::Stop).await {
                Ok(()) => self.commands.closed().await,
                Err(error) => {
                    tracing::debug!(
                        owner = %self.owner,
                        %error,
                        "the Windows desktop already stopped"
                    );
                }
            }
        };
        if let Err(error) = tokio::time::timeout(Duration::from_secs(2), shutdown).await {
            tracing::warn!(
                owner = %self.owner,
                %error,
                "the Windows desktop thread did not exit in time"
            );
        }
    }
}

#[cfg(test)]
#[path = "../tests/windows.rs"]
mod tests;
