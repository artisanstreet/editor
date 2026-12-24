use crate::shared::platform::{Consent, Decision};
use artisan_api::desktop::shared::EntryFailure;
use desktop_service::ipc::{ScreenSession, SessionScene};
use std::{path::PathBuf, process::Stdio};
use tokio::{
    io::AsyncWriteExt as _,
    process::{Child, ChildStdin, Command},
    sync::watch,
};

struct Indicator {
    child: Child,
    counts: ChildStdin,
}

pub struct MacConsent {
    program: PathBuf,
    session: watch::Receiver<ScreenSession>,
    indicator: Option<Indicator>,
}

impl std::fmt::Debug for MacConsent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacConsent").finish_non_exhaustive()
    }
}

impl Indicator {
    fn open(program: &PathBuf) -> std::io::Result<Self> {
        let mut child = Command::new(program)
            .arg("sharing")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let counts = child
            .stdin
            .take()
            .expect("invariant: the sharing indicator has piped input");
        Ok(Self { child, counts })
    }

    async fn count(&mut self, viewers: usize) -> std::io::Result<()> {
        self.counts
            .write_all(format!("{viewers}\n").as_bytes())
            .await
    }
}

impl MacConsent {
    pub(super) fn open(session: watch::Receiver<ScreenSession>) -> Result<Self, EntryFailure> {
        let program = std::env::current_exe().map_err(|error| {
            tracing::warn!(%error, "find the desktop helper program");
            EntryFailure::HelperFailed
        })?;
        Ok(Self {
            program,
            session,
            indicator: None,
        })
    }

    fn someone_can_see(&self) -> bool {
        match self.session.borrow().scene {
            SessionScene::Active { .. } => true,
            SessionScene::Locked { .. } | SessionScene::SignIn => false,
        }
    }
}

impl Consent for MacConsent {
    async fn ask(&mut self, name: &str) -> Result<Decision, EntryFailure> {
        if !self.someone_can_see() {
            return Err(EntryFailure::ApprovalExpired);
        }
        let status = Command::new(&self.program)
            .arg("ask")
            .arg(name)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await
            .map_err(|error| {
                tracing::warn!(%error, "ask the person at the computer");
                EntryFailure::HelperFailed
            })?;
        match status.code() {
            Some(0) => Ok(Decision::Allow),
            Some(1) => Ok(Decision::Decline),
            Some(_) | None => {
                tracing::warn!(%status, "the desktop prompt ended without an answer");
                Err(EntryFailure::HelperFailed)
            }
        }
    }

    async fn show_sharing(&mut self, viewers: usize) {
        if viewers == 0 {
            self.indicator = None;
            return;
        }
        if self.indicator.is_none() {
            match Indicator::open(&self.program) {
                Ok(indicator) => self.indicator = Some(indicator),
                Err(error) => {
                    tracing::warn!(%error, "show that the screen is shared");
                    return;
                }
            }
        }
        if let Some(indicator) = &mut self.indicator
            && let Err(error) = indicator.count(viewers).await
        {
            tracing::warn!(%error, "tell the sharing indicator who is watching");
        }
    }

    async fn stopped(&mut self) {
        let Some(indicator) = &mut self.indicator else {
            return std::future::pending().await;
        };
        match indicator.child.wait().await {
            Ok(status) if status.success() => self.indicator = None,
            Ok(status) => {
                tracing::warn!(%status, "the sharing indicator ended by itself");
                self.indicator = None;
                std::future::pending::<()>().await;
            }
            Err(error) => {
                tracing::warn!(%error, "wait for the sharing indicator");
                self.indicator = None;
                std::future::pending::<()>().await;
            }
        }
    }
}
