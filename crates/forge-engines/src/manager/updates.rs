use super::{Engines, InstallError, Layout, install};
use crate::engines::{Artifact, Feed, host_spec};
use artisan_api::EngineId;
use futures::StreamExt as _;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

const INTERVAL: Duration = Duration::from_hours(1);
const FIRST_RETRY: Duration = Duration::from_mins(1);
const CHECK_IDLE: Duration = Duration::from_secs(15);

trait Releases: Sync {
    async fn latest(&self, feed: Feed) -> Result<String, install::LatestVersionError>;
    async fn resolve(
        &self,
        feed: Feed,
        version: &str,
    ) -> Result<install::Resolved, install::ResolveError>;
}

impl Releases for reqwest::Client {
    async fn latest(&self, feed: Feed) -> Result<String, install::LatestVersionError> {
        install::latest_version(self, feed).await
    }

    async fn resolve(
        &self,
        feed: Feed,
        version: &str,
    ) -> Result<install::Resolved, install::ResolveError> {
        install::resolve(self, feed, version).await
    }
}

#[derive(Debug, thiserror::Error)]
enum UpdateError {
    #[error(transparent)]
    Install(#[from] InstallError),
    #[error("read the {} auto-update selection", engine.display_name())]
    Selection {
        engine: EngineId,
        #[source]
        source: install::ReadPointerError,
    },
    #[error("the {} feed reports an invalid release {version}", engine.display_name())]
    Version {
        engine: EngineId,
        version: String,
        #[source]
        source: semver::Error,
    },
    #[error("check the staged {} {version} program", engine.display_name())]
    Probe {
        engine: EngineId,
        version: String,
        #[source]
        source: crate::process::ProbeError,
    },
    #[error("the staged {} program did not report {version} ({status})", engine.display_name())]
    UnexpectedVersion {
        engine: EngineId,
        version: String,
        status: std::process::ExitStatus,
    },
    #[error("open the {} usage lock", engine.display_name())]
    Usage {
        engine: EngineId,
        #[source]
        source: install::UsageLockError,
    },
    #[error("check whether {} is idle", engine.display_name())]
    Idle {
        engine: EngineId,
        #[source]
        source: std::io::Error,
    },
    #[error("wait for the {} update", engine.display_name())]
    Task {
        engine: EngineId,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("prepare the {} update", engine.display_name())]
    Timeout {
        engine: EngineId,
        #[source]
        source: tokio::time::error::Elapsed,
    },
}

struct Candidate {
    current: String,
    version: String,
    staged: install::Staged,
}

enum Cycle {
    Checked,
    Recheck,
}

enum Activation {
    Busy,
    Superseded,
    Switched,
}

impl Candidate {
    fn activate(&self, layout: &Layout, engine: EngineId) -> Result<Activation, UpdateError> {
        let current = layout
            .following(engine)
            .map_err(|source| UpdateError::Selection { engine, source })?;
        if current.as_ref() != Some(&self.current) {
            return Ok(Activation::Superseded);
        }
        let usage = install::usage_lock(&layout.home(engine))
            .map_err(|source| UpdateError::Usage { engine, source })?;
        match fs2::FileExt::try_lock_exclusive(&usage) {
            Ok(()) => {}
            Err(error) if error.kind() == fs2::lock_contended_error().kind() => {
                return Ok(Activation::Busy);
            }
            Err(source) => return Err(UpdateError::Idle { engine, source }),
        }
        self.staged
            .activate(layout, install::Selection::Latest)
            .map_err(InstallError::Fetch)?;
        Ok(Activation::Switched)
    }
}

impl Engines {
    pub async fn keep_updated(&self) {
        futures::stream::iter(EngineId::ALL)
            .for_each_concurrent(None, |engine| async move {
                if let Some(artifact) = host_spec(engine).artifact {
                    self.follow(engine, artifact, &self.inner.http).await;
                }
            })
            .await;
    }

    async fn follow(&self, engine: EngineId, artifact: Artifact, releases: &impl Releases) -> ! {
        let mut retry = FIRST_RETRY;
        loop {
            let delay = match self.update_when_idle(engine, artifact, releases).await {
                Ok(Cycle::Recheck) => continue,
                Ok(Cycle::Checked) => {
                    retry = FIRST_RETRY;
                    INTERVAL
                }
                Err(error) => {
                    tracing::warn!(%engine, error = %diagnostics::chain(&error), ?retry, "keeping the installed engine");
                    let delay = retry;
                    retry = (retry * 2).min(INTERVAL);
                    delay
                }
            };
            tokio::time::sleep(delay).await;
        }
    }

    async fn update_when_idle(
        &self,
        engine: EngineId,
        artifact: Artifact,
        releases: &impl Releases,
    ) -> Result<Cycle, UpdateError> {
        let prepared = tokio::time::timeout(
            Duration::from_mins(30),
            self.prepare_update(engine, artifact, releases),
        )
        .await
        .map_err(|source| UpdateError::Timeout { engine, source })??;
        let Some(candidate) = prepared else {
            return Ok(Cycle::Checked);
        };
        self.activate_when_idle(engine, artifact.feed, releases, Arc::new(candidate))
            .await
    }

    async fn activate_when_idle(
        &self,
        engine: EngineId,
        feed: Feed,
        releases: &impl Releases,
        candidate: Arc<Candidate>,
    ) -> Result<Cycle, UpdateError> {
        let mut checked = Instant::now();
        loop {
            let layout = self.inner.layout.clone();
            let install = install::lock(&layout, engine)
                .await
                .map_err(|source| InstallError::Lock { engine, source })?;
            let staged = Arc::clone(&candidate);
            let (guard, activation) =
                tokio::task::spawn_blocking(move || (install, staged.activate(&layout, engine)))
                    .await
                    .map_err(|source| UpdateError::Task { engine, source })?;
            match activation? {
                Activation::Superseded => return Ok(Cycle::Checked),
                Activation::Switched => {
                    self.finish(engine, Ok(candidate.version.clone())).await?;
                    return Ok(Cycle::Checked);
                }
                Activation::Busy => drop(guard),
            }
            tokio::select! {
                () = self.slot(engine).released.notified() => {}
                () = tokio::time::sleep(CHECK_IDLE) => {}
            }
            if checked.elapsed() >= INTERVAL {
                let latest = releases
                    .latest(feed)
                    .await
                    .map_err(|source| InstallError::Latest { engine, source })?;
                if latest != candidate.version {
                    return Ok(Cycle::Recheck);
                }
                checked = Instant::now();
            }
        }
    }

    async fn prepare_update(
        &self,
        engine: EngineId,
        artifact: Artifact,
        releases: &impl Releases,
    ) -> Result<Option<Candidate>, UpdateError> {
        let layout = self.inner.layout.clone();
        let current = tokio::task::spawn_blocking(move || layout.following(engine))
            .await
            .map_err(|source| UpdateError::Task { engine, source })?
            .map_err(|source| UpdateError::Selection { engine, source })?;
        let Some(current) = current else {
            return Ok(None);
        };
        let Ok(installed) = semver::Version::parse(&current) else {
            tracing::info!(%engine, %current, "leaving an unversioned engine in place");
            return Ok(None);
        };
        let version = releases
            .latest(artifact.feed)
            .await
            .map_err(|source| InstallError::Latest { engine, source })?;
        let available =
            semver::Version::parse(&version).map_err(|source| UpdateError::Version {
                engine,
                version: version.clone(),
                source,
            })?;
        if !available.pre.is_empty() || !available.cmp_precedence(&installed).is_gt() {
            return Ok(None);
        }
        Self::validate_version(engine, &version).map_err(InstallError::Version)?;
        let resolved = releases
            .resolve(artifact.feed, &version)
            .await
            .map_err(|source| InstallError::Resolve {
                engine,
                version: version.clone(),
                source,
            })?;
        let staged = install::stage(
            &self.inner.layout,
            &self.inner.http,
            engine,
            artifact,
            &resolved,
            &drop,
        )
        .await
        .map_err(InstallError::Fetch)?;
        let program = staged.program();
        let mut command = tokio::process::Command::new(&program);
        command
            .arg("--version")
            .current_dir(staged.home())
            .stdin(std::process::Stdio::null())
            .envs(crate::engines::environment(
                engine,
                Some(&program),
                staged.home(),
            ))
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT");
        let output = crate::process::probe(command, Duration::from_secs(20), 4096)
            .await
            .map_err(|source| UpdateError::Probe {
                engine,
                version: version.clone(),
                source,
            })?;
        if !output.status.success()
            || !String::from_utf8_lossy(&output.stdout)
                .split_whitespace()
                .any(|word| word.trim_start_matches('v') == version)
        {
            return Err(UpdateError::UnexpectedVersion {
                engine,
                version,
                status: output.status,
            });
        }
        Ok(Some(Candidate {
            current,
            version,
            staged,
        }))
    }
}

#[cfg(test)]
#[path = "../../tests/manager/updates.rs"]
mod tests;
