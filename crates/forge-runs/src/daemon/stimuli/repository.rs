use artisan_api::{Project, ProjectId};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub(in crate::daemon) enum ReadError {
    #[error("launch {program} in project {project}")]
    Launch {
        project: ProjectId,
        program: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("{program} timed out in project {project}")]
    Timeout {
        project: ProjectId,
        program: &'static str,
        #[source]
        source: tokio::time::error::Elapsed,
    },
    #[error("{program} returned {status} in project {project}")]
    Exit {
        project: ProjectId,
        program: &'static str,
        status: ExitStatus,
    },
    #[error("decode {program} output in project {project}")]
    Text {
        project: ProjectId,
        program: &'static str,
        #[source]
        source: std::string::FromUtf8Error,
    },
    #[error("locate test directory {} in project {project}",path.display())]
    Directory {
        project: ProjectId,
        path: std::path::PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("read the current revision in project {project}")]
    Revision { project: ProjectId },
}

async fn run(project: &Project, program: &'static str, args: &[&str]) -> Result<String, ReadError> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.kill_on_drop(true)
        .current_dir(&project.path)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let output = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|source| ReadError::Timeout {
            project: project.id.clone(),
            program,
            source,
        })?
        .map_err(|source| ReadError::Launch {
            project: project.id.clone(),
            program,
            source,
        })?;
    if !output.status.success() {
        return Err(ReadError::Exit {
            project: project.id.clone(),
            program,
            status: output.status,
        });
    }
    String::from_utf8(output.stdout).map_err(|source| ReadError::Text {
        project: project.id.clone(),
        program,
        source,
    })
}

pub(super) async fn revision(project: &Project) -> Result<String, ReadError> {
    let output = run(project, "git", &["rev-parse", "--verify", "HEAD"]).await?;
    let revision = output.trim();
    if !matches!(revision.len(), 40 | 64) || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(ReadError::Revision {
            project: project.id.clone(),
        });
    }
    Ok(revision.to_owned())
}

pub(super) async fn directory(
    project: &Project,
    cwd: Option<&str>,
) -> Result<Option<String>, ReadError> {
    let Some(cwd) = cwd.filter(|cwd| !matches!(*cwd, "" | ".")) else {
        return Ok(Some(".".to_owned()));
    };
    let root = tokio::fs::canonicalize(&project.path)
        .await
        .map_err(|source| ReadError::Directory {
            project: project.id.clone(),
            path: project.path.clone().into(),
            source,
        })?;
    let path = root.join(cwd);
    let dir = match tokio::fs::canonicalize(&path).await {
        Ok(dir) => dir,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ReadError::Directory {
                project: project.id.clone(),
                path,
                source,
            });
        }
    };
    let Ok(relative) = dir.strip_prefix(root) else {
        return Ok(None);
    };
    if relative.as_os_str().is_empty() {
        return Ok(Some(".".to_owned()));
    }
    Ok(relative
        .to_str()
        .filter(|path| {
            path.len() <= 256
                && path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-/\\".contains(&b))
        })
        .map(str::to_owned))
}

pub(super) async fn clean(project: &Project) -> Result<bool, ReadError> {
    let status = run(
        project,
        "git",
        &[
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
        ],
    )
    .await?;
    Ok(status.is_empty())
}

pub(super) async fn pull_requests(project: &Project) -> Result<String, ReadError> {
    let branch = run(project, "git", &["branch", "--show-current"]).await?;
    if branch.trim().is_empty() {
        return Ok("[]".to_owned());
    }
    run(
        project,
        "gh",
        &[
            "pr",
            "list",
            "--head",
            branch.trim(),
            "--limit",
            "1",
            "--state",
            "open",
            "--json",
            "headRefOid,url,number,statusCheckRollup,reviewDecision,reviews",
        ],
    )
    .await
}
