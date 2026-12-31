use super::{AccessError, Login, Slot, Stored, files};
use crate::Engines;
use artisan_api::EngineId;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(60);
const LOOK_EVERY: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Renewal {
    Renewed(Login),
    Revoked,
    Unchanged,
}

#[derive(Debug, thiserror::Error)]
pub enum RenewError {
    #[error("{engine} is not installed")]
    Missing { engine: EngineId },
    #[error("the {engine} login changed before Forge could renew it")]
    Changed { engine: EngineId },
    #[error("read or write the {engine} login while renewing it")]
    Access {
        engine: EngineId,
        #[source]
        source: AccessError,
    },
    #[error("run {engine} to renew its login")]
    Run {
        engine: EngineId,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("{engine} didn't renew its login within {}s", TIMEOUT.as_secs())]
    TimedOut { engine: EngineId },
}

impl Engines {
    pub async fn renew_credential(
        &self,
        slot: &Slot,
        login: &Login,
    ) -> Result<Renewal, RenewError> {
        let engine = slot.engine();
        let lease = self.lease(engine).ok_or(RenewError::Missing { engine })?;
        let stored = self
            .credential(slot)
            .await
            .map_err(|source| RenewError::Access { engine, source })?;
        if stored.login() != Some(login) {
            return Err(RenewError::Changed { engine });
        }
        let home = self.login_home(slot);
        match engine {
            EngineId::Claude => claude(lease.path(), &home, login).await,
            EngineId::Codex => codex(lease.path(), &home, login).await,
            EngineId::Antigravity | EngineId::OpenCode => {
                unreachable!("invariant: Forge never renews {engine} logins itself")
            }
        }
    }
}

async fn claude(binary: &Path, home: &Path, login: &Login) -> Result<Renewal, RenewError> {
    let engine = EngineId::Claude;
    let access = |source| RenewError::Access { engine, source };
    let expired = login.expired_copy().map_err(access)?;
    files::save(home, &expired).map_err(access)?;
    let mut run = tokio::spawn({
        let (binary, home) = (binary.to_owned(), home.to_owned());
        async move {
            crate::account::run_short(
                engine,
                &binary,
                &home,
                &[
                    "-p",
                    "/usage",
                    "--output-format",
                    "json",
                    "--strict-mcp-config",
                ],
                TIMEOUT,
            )
            .await
        }
    });
    let ran = loop {
        tokio::select! {
            ran = &mut run => break ran.map_err(|source| RenewError::Run {
                engine,
                source: Box::new(source),
            })?,
            () = tokio::time::sleep(LOOK_EVERY) => {
                if let Some(renewed) = rotated(home, &expired) {
                    return Ok(Renewal::Renewed(renewed));
                }
            }
        }
    };
    match files::load(engine, home).map_err(access)? {
        Stored::Present(current) if current == expired => {
            files::save(home, login).map_err(access)?;
            ran.map_err(|source| RenewError::Run {
                engine,
                source: Box::new(source),
            })?;
            Ok(Renewal::Unchanged)
        }
        Stored::Present(current) => Ok(Renewal::Renewed(current)),
        Stored::Absent | Stored::Revoked => Ok(Renewal::Revoked),
    }
}

fn rotated(home: &Path, expired: &Login) -> Option<Login> {
    match files::load(EngineId::Claude, home) {
        Ok(Stored::Present(current)) if current != *expired => Some(current),
        Ok(Stored::Present(_) | Stored::Absent | Stored::Revoked) => None,
        Err(error) => {
            tracing::debug!(error = %diagnostics::chain(&error), "the Claude login can't be read while it is being renewed");
            None
        }
    }
}

async fn codex(binary: &Path, home: &Path, login: &Login) -> Result<Renewal, RenewError> {
    let engine = EngineId::Codex;
    let command = crate::account::engine_command(engine, binary, home);
    let answer: Value = tokio::time::timeout(TIMEOUT, async {
        let mut session = crate::rpc::Session::codex(command).await?;
        session
            .call("account/read", json!({ "refreshToken": true }))
            .await
    })
    .await
    .map_err(|_elapsed| RenewError::TimedOut { engine })?
    .map_err(|source| RenewError::Run {
        engine,
        source: Box::new(source),
    })?;
    match files::load(engine, home).map_err(|source| RenewError::Access { engine, source })? {
        Stored::Present(current) if current != *login => Ok(Renewal::Renewed(current)),
        Stored::Present(_) if answer["account"].is_null() => Ok(Renewal::Revoked),
        Stored::Present(_) => Ok(Renewal::Unchanged),
        Stored::Absent | Stored::Revoked => Ok(Renewal::Revoked),
    }
}
