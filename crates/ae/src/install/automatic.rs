use super::{
    Carried, EditorPlace, ForgePlace, Forwarded, HandOverError, InstallAppError, InstallArgs,
    InstallHereError, InstallLockError, Installed, InstalledError, InstalledVersion, Installing,
    Mode, ORIGIN_FILE, Origin, RecoverError, Release, ResolveError, RunningEditor, Source,
    hand_over, install_here, install_lock, installed, interrupted_apps, os, recover_holding,
    release,
};
use crate::paths::{self, LocateError};
use artisan_paths::App;
use artisan_updates::Step;
use semver::Version;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
pub(crate) enum SelectionError {
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Installed(#[from] InstalledError),
    #[error("read the release source at {}", path.display())]
    Source {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unrecognized release source in {}", path.display())]
    InvalidSource { path: PathBuf },
    #[error("read the installed {} version {version}", app.display_name())]
    Version {
        app: App,
        version: String,
        #[source]
        source: semver::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CheckError {
    #[error(transparent)]
    Schedule(#[from] artisan_updates::ScheduleError),
    #[error(transparent)]
    Release(#[from] CheckReleaseError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum CheckReleaseError {
    #[error(transparent)]
    Selection(#[from] SelectionError),
    #[error("start the release check")]
    Runtime(#[source] std::io::Error),
    #[error(transparent)]
    Resolve(#[from] ResolveError),
    #[error("read the signed version {version}")]
    Version {
        version: String,
        #[source]
        source: semver::Error,
    },
    #[error(transparent)]
    Install(#[from] HandOverError),
    #[error(transparent)]
    Recover(#[from] ApplyError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ApplyError {
    #[error(transparent)]
    Lock(#[from] InstallLockError),
    #[error(transparent)]
    Recover(#[from] RecoverError),
    #[error(transparent)]
    Selection(#[from] SelectionError),
    #[error(transparent)]
    Locate(#[from] LocateError),
    #[error(transparent)]
    Activity(#[from] forge_runs::maintenance::LockError),
    #[error("prepare Forge's data folder {}", path.display())]
    Prepare {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the signed release is {expected} but its installer is {actual}")]
    Version {
        expected: String,
        actual: &'static str,
    },
    #[error("the installer for {version} does not carry {}", app.display_name())]
    Missing { app: App, version: String },
    #[error("Forge is still busy after {waited:?}")]
    Busy { waited: Duration },
    #[error(transparent)]
    Install(#[from] InstallHereError),
}

struct Managed {
    feed: String,
    version: Version,
}

fn channel(url: String) -> Option<String> {
    match url.strip_prefix(release::RELEASES) {
        Some(path) if path.starts_with("download/v") => None,
        Some(_) => Some(release::DEFAULT_FEED.to_owned()),
        None => Some(url),
    }
}

fn managed(app: App) -> Result<Option<Managed>, SelectionError> {
    let Installed::Present(InstalledVersion::Known(version)) = installed(app)? else {
        return Ok(None);
    };
    let path = paths::dir(app)?.join(ORIGIN_FILE);
    let origin = match fs::read_to_string(&path) {
        Ok(text) => Origin::parse(&text).ok_or(SelectionError::InvalidSource { path })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(SelectionError::Source { path, source }),
    };
    let Origin::Feed(url) = origin else {
        return Ok(None);
    };
    let Some(feed) = channel(url) else {
        return Ok(None);
    };
    let version = Version::parse(&version).map_err(|source| SelectionError::Version {
        app,
        version,
        source,
    })?;
    if !version.pre.is_empty() && !version.pre.as_str().starts_with("nightly.") {
        return Ok(None);
    }
    Ok(Some(Managed { feed, version }))
}

fn outdated(feed: &str, version: &Version) -> Result<Vec<App>, SelectionError> {
    let mut apps = Vec::new();
    if version.pre.is_empty()
        && let Some(ae) = managed(App::Ae)?
        && ae.feed == feed
        && !ae.version.cmp_precedence(version).is_gt()
    {
        for app in [App::Editor, App::Ae, App::Forge] {
            if let Some(current) = managed(app)?
                && current.feed == feed
                && current.version.cmp_precedence(version).is_lt()
            {
                apps.push(app);
            }
        }
    }
    Ok(apps)
}

pub(crate) fn check() -> Result<(), CheckError> {
    let Some(check) = artisan_updates::Check::begin()? else {
        return Ok(());
    };
    match check_release() {
        Ok(()) => Ok(check.complete()?),
        Err(error) => {
            let step = match &error {
                CheckReleaseError::Selection(_) => Step::Selection,
                CheckReleaseError::Resolve(_)
                | CheckReleaseError::Runtime(_)
                | CheckReleaseError::Version { .. } => Step::Manifest,
                CheckReleaseError::Install(_) => Step::Installer,
                CheckReleaseError::Recover(_) => Step::Recovery,
            };
            if let Err(record) = check.failed(step) {
                tracing::warn!(error = %diagnostics::chain(&record), "could not schedule the next release check");
            }
            Err(error.into())
        }
    }
}

fn check_release() -> Result<(), CheckReleaseError> {
    recover()?;
    let Some(current) = managed(App::Ae)? else {
        return Ok(());
    };
    let runtime = tokio::runtime::Runtime::new().map_err(CheckReleaseError::Runtime)?;
    let source = Source::Url(current.feed.clone());
    let Release::Feed(feed) = runtime.block_on(release::resolve(
        &source,
        Carried::default(),
        release::LIMITS,
    ))?
    else {
        unreachable!("invariant: a release URL resolves to a signed feed")
    };
    let version = Version::parse(feed.version()).map_err(|source| CheckReleaseError::Version {
        version: feed.version().to_owned(),
        source,
    })?;
    let mut apps = outdated(&current.feed, &version)?;
    apps.retain(|app| *app != App::Editor || feed.ships(App::Editor, os()));
    if !apps.is_empty() {
        let editor = if apps.contains(&App::Editor) {
            EditorPlace::Here
        } else {
            EditorPlace::Skip
        };
        let forge = if apps.contains(&App::Forge) {
            ForgePlace::Here
        } else {
            ForgePlace::Skip
        };
        hand_over(
            &runtime,
            &feed,
            &editor,
            &forge,
            &Forwarded::Automatic { version },
        )?;
    }
    Ok(())
}

fn pause() -> Result<Option<fs::File>, ApplyError> {
    let path = paths::data(App::Forge)?;
    artisan_paths::private::create_directories(&path).map_err(|source| ApplyError::Prepare {
        path: path.clone(),
        source,
    })?;
    Ok(forge_runs::maintenance::pause_if_idle(&path)?)
}

fn recover_if_idle(installing: &Installing) -> Result<bool, ApplyError> {
    let pending = interrupted_apps()?;
    if pending.is_empty() {
        return Ok(true);
    }
    let _pause = if pending.iter().any(|(app, _)| *app == App::Forge) {
        let Some(guard) = pause()? else {
            return Ok(false);
        };
        Some(guard)
    } else {
        None
    };
    recover_holding(installing)?;
    Ok(true)
}

fn recover() -> Result<(), ApplyError> {
    if !recover_if_idle(&install_lock()?)? {
        return Err(ApplyError::Busy {
            waited: Duration::ZERO,
        });
    }
    Ok(())
}

pub(super) fn apply(args: &InstallArgs, expected: &Version) -> Result<(), ApplyError> {
    let actual = env!("CARGO_PKG_VERSION");
    if expected.to_string() != actual {
        return Err(ApplyError::Version {
            expected: expected.to_string(),
            actual,
        });
    }
    let feed = args
        .feed
        .as_deref()
        .expect("invariant: --automatic requires --feed");
    let release = Release::Bundled(args.carried());
    let started = Instant::now();
    loop {
        if try_apply(args, &release, feed, expected)? {
            return Ok(());
        }
        loop {
            if started.elapsed() >= Duration::from_hours(1) {
                return Err(ApplyError::Busy {
                    waited: started.elapsed(),
                });
            }
            std::thread::sleep(Duration::from_secs(10));
            if pause()?.is_some() {
                break;
            }
        }
    }
}

fn try_apply(
    args: &InstallArgs,
    release: &Release,
    feed: &str,
    version: &Version,
) -> Result<bool, ApplyError> {
    let installing = install_lock()?;
    if !recover_if_idle(&installing)? {
        return Ok(false);
    }
    let mut apps = outdated(feed, version)?;
    apps.retain(|app| match app {
        App::Editor => args.editor == Some(EditorPlace::Here),
        App::Forge => args.forge == Some(ForgePlace::Here),
        App::Ae => true,
    });
    for app in &apps {
        if !release.has(*app, os()) {
            return Err(ApplyError::Missing {
                app: *app,
                version: version.to_string(),
            });
        }
    }
    match install_here(
        release,
        &Origin::Feed(feed.to_owned()),
        &apps,
        Mode::Automatic,
        &mut RunningEditor::Untouched,
    ) {
        Ok(()) => Ok(true),
        Err(InstallHereError::App { source, .. }) if matches!(*source, InstallAppError::Busy) => {
            Ok(false)
        }
        Err(source) => Err(source.into()),
    }
}
