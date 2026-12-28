use artisan_api::{ItemId, RunId};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const GIB: u64 = 1 << 30;
const WARN: u64 = 10 * GIB;
const STOP: u64 = 3 * GIB;
const REARM: u64 = 12 * GIB;
const MARGIN: u64 = GIB;
const EXHAUSTED: u64 = GIB / 4;

pub(crate) type FreeSpace = Arc<dyn Fn(&Path) -> std::io::Result<u64> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Probe {
    pub(crate) free_space: FreeSpace,
    pub(crate) every: Duration,
}

impl std::fmt::Debug for Probe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Probe")
            .field("every", &self.every)
            .finish_non_exhaustive()
    }
}

impl Probe {
    pub(crate) fn system() -> Self {
        Self {
            free_space: Arc::new(|path| fs2::available_space(path)),
            every: Duration::from_secs(15),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DiskId(DiskKey);

#[cfg(unix)]
type DiskKey = u64;
#[cfg(windows)]
type DiskKey = PathBuf;

#[derive(Clone, Debug)]
pub(crate) struct Disk {
    id: DiskId,
    mount: PathBuf,
}

enum Pressure {
    Low(Disk),
    Stable,
    Recovered(DiskId),
}

impl Pressure {
    fn measured(free: u64, id: DiskId, mount: impl FnOnce(&DiskId) -> PathBuf) -> Self {
        if free < WARN {
            let mount = mount(&id);
            Self::Low(Disk { id, mount })
        } else if free >= REARM {
            Self::Recovered(id)
        } else {
            Self::Stable
        }
    }

    #[cfg(unix)]
    fn at(path: &Path, free: u64) -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let path = path.canonicalize()?;
        let device = path.metadata()?.dev();
        Ok(Self::measured(free, DiskId(device), |id| {
            path.ancestors()
                .take_while(|folder| {
                    folder
                        .metadata()
                        .is_ok_and(|metadata| metadata.dev() == id.0)
                })
                .last()
                .unwrap_or(&path)
                .to_path_buf()
        }))
    }

    #[cfg(windows)]
    fn at(path: &Path, free: u64) -> std::io::Result<Self> {
        use std::path::{Component, Prefix};
        let path = path.canonicalize()?;
        let mount = match path.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::VerbatimDisk(letter) | Prefix::Disk(letter) => {
                    PathBuf::from(format!("{}:", char::from(letter.to_ascii_uppercase())))
                }
                Prefix::VerbatimUNC(server, share) | Prefix::UNC(server, share) => {
                    PathBuf::from(format!(
                        r"\\{}\{}",
                        server.to_string_lossy(),
                        share.to_string_lossy()
                    ))
                }
                Prefix::Verbatim(_) | Prefix::DeviceNS(_) => PathBuf::from(prefix.as_os_str()),
            },
            Some(
                Component::RootDir
                | Component::CurDir
                | Component::ParentDir
                | Component::Normal(_),
            )
            | None => path,
        };
        Ok(Self::measured(free, DiskId(mount), |id| id.0.clone()))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Reading {
    started: Instant,
    finished: Instant,
}

pub(crate) struct Shortage {
    pub(crate) disk: Disk,
    pub(crate) reading: Reading,
    pub(crate) free: u64,
    pub(crate) stop_below: u64,
}

pub(crate) enum Finding {
    Full { path: PathBuf, free: u64 },
    Low(Shortage),
    Recovered(DiskId, Reading),
}

pub(crate) struct Watch {
    probe: Probe,
    paths: Vec<PathBuf>,
    interval: tokio::time::Interval,
    stop_below: Option<u64>,
}

impl Watch {
    pub(crate) fn new(probe: Probe, paths: Vec<PathBuf>) -> Self {
        let first = tokio::time::Instant::now() + probe.every;
        let mut interval = tokio::time::interval_at(first, probe.every);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Self {
            probe,
            paths,
            interval,
            stop_below: None,
        }
    }

    pub(crate) async fn due(&mut self) {
        self.interval.tick().await;
    }

    pub(crate) async fn check(&mut self) -> Vec<Finding> {
        let (probe, paths) = (Arc::clone(&self.probe.free_space), self.paths.clone());
        let started = Instant::now();
        let measured = tokio::task::spawn_blocking(move || {
            paths
                .into_iter()
                .filter_map(|path| {
                    match probe(&path).and_then(|free| Ok((Pressure::at(&path, free)?, free))) {
                        Ok((pressure, free)) => Some((path, pressure, free)),
                        Err(error) => {
                            tracing::debug!(path = %path.display(), "read free disk space: {error}");
                            None
                        }
                    }
                })
                .collect::<Vec<_>>()
        })
        .await;
        let measured = match measured {
            Ok(measured) => measured,
            Err(error) => {
                tracing::warn!(paths = ?self.paths, "read free disk space task: {error}");
                return Vec::new();
            }
        };
        let reading = Reading {
            started,
            finished: Instant::now(),
        };
        let Some((path, _, free)) = measured.iter().min_by_key(|(_, _, free)| *free) else {
            return Vec::new();
        };
        let stop_below = match self.stop_below {
            None => STOP.min(free.saturating_sub(MARGIN)),
            Some(_) if *free >= STOP => STOP,
            Some(line) => line,
        }
        .max(EXHAUSTED);
        self.stop_below = Some(stop_below);
        if *free < stop_below {
            return vec![Finding::Full {
                path: path.clone(),
                free: *free,
            }];
        }
        measured
            .into_iter()
            .filter_map(|(_, pressure, free)| match pressure {
                Pressure::Low(disk) => Some(Finding::Low(Shortage {
                    disk,
                    reading,
                    free,
                    stop_below,
                })),
                Pressure::Recovered(id) => Some(Finding::Recovered(id, reading)),
                Pressure::Stable => None,
            })
            .collect()
    }
}

#[derive(Debug)]
enum Request {
    Sent { run: RunId, message: ItemId },
    Read,
}

#[derive(Debug, Default)]
pub(crate) struct Cleanups {
    requests: BTreeMap<DiskId, Request>,
    changed: BTreeMap<DiskId, Instant>,
}

impl Cleanups {
    fn outdated(&self, id: &DiskId, reading: Reading) -> bool {
        self.changed
            .get(id)
            .is_some_and(|changed| reading.started < *changed)
    }

    pub(crate) fn needs_agent(
        &self,
        Shortage { disk, reading, .. }: &Shortage,
        live: impl FnOnce(&RunId) -> bool,
    ) -> bool {
        if self.outdated(&disk.id, *reading) {
            return false;
        }
        match self.requests.get(&disk.id) {
            None => true,
            Some(Request::Sent { run, .. }) => !live(run),
            Some(Request::Read) => false,
        }
    }

    pub(crate) fn sent(
        &mut self,
        Shortage { disk, reading, .. }: &Shortage,
        run: RunId,
        message: ItemId,
    ) {
        self.changed.insert(disk.id.clone(), reading.finished);
        self.requests
            .insert(disk.id.clone(), Request::Sent { run, message });
    }

    pub(crate) fn read(&mut self, accepted: &ItemId) {
        for request in self.requests.values_mut() {
            if matches!(request, Request::Sent { message, .. } if message == accepted) {
                *request = Request::Read;
            }
        }
    }

    pub(crate) fn recovered(&mut self, id: &DiskId, reading: Reading) {
        if self.outdated(id, reading) {
            return;
        }
        self.changed.insert(id.clone(), reading.finished);
        self.requests.remove(id);
    }
}

pub(crate) fn steer(shortage: &Shortage, running: usize) -> String {
    let chosen = if running > 1 {
        format!("picked you as the only recipient among {running} running threads")
    } else {
        "picked you because yours is the only running thread".to_owned()
    };
    format!(
        "<artisan_editor>\n\
         An Artisan Editor watchdog has interjected in your thread and {chosen}. \
         Resolve the following task:\n\n\
         {} has less than {} left ({} free). Below {}, Artisan Editor automatically stops \
         every thread using it. Free up storage by deleting build outputs, caches and \
         dependency folders that can be recreated. First check that no running process or \
         other thread is using them, and keep the ones your own project needs right now. \
         Remove a worktree only if it's clean, its branch is merged and nothing is using it. \
         Never delete source, uncommitted or unmerged work, or data directories. If you're \
         unsure about something, leave it and say so.\n\n\
         Do this yourself without handing it to other agents. Continue your original request \
         once finished.\n\
         </artisan_editor>",
        shortage.disk.mount.display(),
        gib(WARN),
        gib(shortage.free),
        gib(shortage.stop_below),
    )
}

pub(crate) fn stopped(path: &Path, free: u64) -> String {
    format!(
        "Stopped: only {} free on {}. Free space, then send a message to carry on.",
        gib(free),
        path.display(),
    )
}

fn gib(bytes: u64) -> String {
    if bytes.is_multiple_of(GIB) {
        return format!("{} GiB", bytes / GIB);
    }
    #[expect(clippy::cast_precision_loss, reason = "a size shown to one decimal")]
    let gib = bytes as f64 / GIB as f64;
    format!("{gib:.1} GiB")
}
