mod clipboard;
mod input;
mod portal;
#[expect(
    unsafe_code,
    reason = "the PipeWire buffer is borrowed until the next stream iteration"
)]
mod stream;

use crate::{
    controls::{Action, Controls},
    frame::Size,
    interactive::{Platform, Update},
};
use artisan_api::{
    DeviceId,
    desktop::{ClipboardError, Failure, Input, Support},
};
use ashpd::desktop::{Session, remote_desktop::RemoteDesktop};
use futures::{FutureExt, StreamExt};
use portal::Portal;
use std::{env, time::Duration};

type Grant = Session<RemoteDesktop>;

pub(super) fn support() -> Support {
    let available = |name| env::var_os(name).is_some_and(|value| !value.is_empty());
    if (available("WAYLAND_DISPLAY")
        || env::var_os("XDG_SESSION_TYPE").is_some_and(|value| value == "wayland"))
        && (available("DBUS_SESSION_BUS_ADDRESS") || available("XDG_RUNTIME_DIR"))
    {
        Support::Wayland
    } else {
        Support::Unsupported
    }
}

pub(super) struct Host {
    owner: DeviceId,
    portal: Portal,
    capture: stream::Capture,
    controls: Controls,
    size: Size,
}

impl Host {
    fn clipboard_error(&self, error: &clipboard::Error) -> ClipboardError {
        tracing::info!(
            owner = %self.owner,
            error = %diagnostics::chain(error),
            "access shared desktop clipboard"
        );
        error.failure()
    }

    async fn input(
        &self,
        action: Action,
        clipboard: &mut Option<String>,
    ) -> Result<Result<(), ClipboardError>, Failure> {
        match action {
            Action::Read => match &self.portal.clipboard {
                Ok(service) => Ok(service
                    .read()
                    .await
                    .map(|text| *clipboard = Some(text))
                    .map_err(|error| self.clipboard_error(&error))),
                Err(error) => Ok(Err(*error)),
            },
            Action::Write(text) => match &self.portal.clipboard {
                Ok(service) => Ok(service
                    .write(text)
                    .await
                    .map_err(|error| self.clipboard_error(&error))),
                Err(error) => Ok(Err(*error)),
            },
            action @ (Action::Move(..)
            | Action::Wheel(..)
            | Action::Key(..)
            | Action::Text(..)
            | Action::Button(..)) => {
                self.portal
                    .input(self.size, action)
                    .await
                    .map_err(|error| {
                        tracing::warn!(
                            owner = %self.owner,
                            error = %diagnostics::chain(&error),
                            "send desktop input"
                        );
                        Failure::Input
                    })?;
                Ok(Ok(()))
            }
        }
    }
}

impl Platform for Host {
    async fn approve(owner: DeviceId) -> Result<Self, Failure> {
        if support() != Support::Wayland {
            return Err(Failure::Unsupported);
        }
        let (portal, fd) = Portal::request(&owner).await.map_err(|error| {
            tracing::info!(
                %owner,
                error = %diagnostics::chain(&error),
                "request Wayland desktop sharing"
            );
            error.failure()
        })?;
        let capture = stream::Capture::open(fd, portal.node)
            .await
            .map_err(|error| {
                tracing::warn!(
                    %owner,
                    error = %diagnostics::chain(&error),
                    "start screen capture"
                );
                error.failure()
            })?;
        let size = capture
            .latest()
            .map_err(|error| {
                tracing::warn!(
                    %owner,
                    error = %diagnostics::chain(error.as_ref()),
                    "get the first screen frame"
                );
                error.failure()
            })?
            .size();
        Ok(Self {
            owner,
            portal,
            capture,
            controls: Controls::default(),
            size,
        })
    }

    fn active(&mut self) -> Result<(), Failure> {
        if self.portal.closed.next().now_or_never().is_some() {
            Err(Failure::Declined)
        } else {
            Ok(())
        }
    }

    async fn update(&mut self, capture: bool, input: Vec<Input>) -> Result<Update, Failure> {
        let surface = self.capture.latest().map_err(|error| {
            tracing::warn!(
                owner = %self.owner,
                error = %diagnostics::chain(error.as_ref()),
                "read a screen frame"
            );
            error.failure()
        })?;
        self.size = surface.size();
        let actions = self.controls.translate(self.size, input).map_err(|error| {
            tracing::warn!(
                owner = %self.owner,
                error = %diagnostics::chain(&error),
                "decode desktop input"
            );
            Failure::Input
        })?;
        let mut clipboard = None;
        let mut error = None;
        for action in actions {
            self.active()?;
            if let Err(failure) = self.input(action, &mut clipboard).await? {
                error = Some(failure);
            }
        }
        if let Some(failure) = error {
            return Ok(Update::ClipboardFailed(failure));
        }
        if !capture {
            return Ok(Update::Input(self.size, clipboard));
        }
        Ok(Update::Image(surface, clipboard))
    }

    async fn stop(mut self) {
        drop(self.capture);
        let release = async {
            for action in self.controls.release() {
                if let Err(error) = self.portal.input(self.size, action).await {
                    tracing::warn!(
                        owner = %self.owner,
                        error = %diagnostics::chain(&error),
                        "release desktop input"
                    );
                }
            }
        };
        if let Err(error) = tokio::time::timeout(Duration::from_secs(1), release).await {
            tracing::warn!(owner = %self.owner, %error, "timed out releasing desktop input");
        }
        self.portal.close().await;
    }
}
