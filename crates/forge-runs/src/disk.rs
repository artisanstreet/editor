use artisan_api::{ItemId, RunId};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) mod identity;

pub(crate) use identity::DiskId;

const GIB: u64 = 1 << 30;
const WARN: u64 = 10 * GIB;
const STOP: u64 = 3 * GIB;
const REARM: u64 = 12 * GIB;
const MARGIN: u64 = GIB;
const EXHAUSTED: u64 = GIB / 4;

pub(crate) type FreeSpace = Arc<dyn Fn(&Path) -> std::io::Result<u64> + Send + Sync>;
pub(crate) type DiskOf = Arc<dyn Fn(&Path) -> std::io::Result<DiskId> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Probe {
    pub(crate) free_space: FreeSpace,
    pub(crate) disk_of: DiskOf,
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
            disk_of: Arc::new(DiskId::holding),
            every: Duration::from_secs(15),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Disk {
    id: DiskId,
    mount: PathBuf,
}

#[derive(Clone, Copy, Debug)]
enum Role {
    Forge,
    Project,
}

impl Role {
    fn stop_below(self, previous: Option<u64>, free: u64) -> u64 {
        match self {
            Self::Forge => match previous {
                None => STOP.min(free.saturating_sub(MARGIN)),
                Some(_) if free >= STOP => STOP,
                Some(line) => line,
            }
            .max(EXHAUSTED),
            Self::Project => EXHAUSTED,
        }
    }
}

enum Pressure {
    Low(Disk),
    Stable,
    Recovered(DiskId),
}

struct Measured {
    path: PathBuf,
    id: DiskId,
    free: u64,
    pressure: Pressure,
}

impl Probe {
    fn measure(&self, path: &Path) -> std::io::Result<Measured> {
        let free = (self.free_space)(path)?;
        let id = (self.disk_of)(path)?;
        let pressure = if free < WARN {
            Pressure::Low(Disk {
                id: id.clone(),
                mount: id.mount(path)?,
            })
        } else if free >= REARM {
            Pressure::Recovered(id.clone())
        } else {
            Pressure::Stable
        };
        Ok(Measured {
            path: path.to_path_buf(),
            id,
            free,
            pressure,
        })
    }

    fn measure_or_log(&self, path: &Path) -> Option<Measured> {
        self.measure(path)
            .inspect_err(|error| {
                tracing::debug!(path = %path.display(), "read free disk space: {error}");
            })
            .ok()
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
    role: Role,
    folder: PathBuf,
}

pub(crate) enum Finding {
    Full { path: PathBuf, free: u64 },
    Low(Shortage),
    Recovered(DiskId, Reading),
}

pub(crate) struct Watch {
    probe: Probe,
    project: PathBuf,
    data: PathBuf,
    interval: tokio::time::Interval,
    stop_below: BTreeMap<DiskId, u64>,
}

impl Watch {
    pub(crate) fn new(probe: Probe, project: PathBuf, data: PathBuf) -> Self {
        let first = tokio::time::Instant::now() + probe.every;
        let mut interval = tokio::time::interval_at(first, probe.every);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Self {
            probe,
            project,
            data,
            interval,
            stop_below: BTreeMap::new(),
        }
    }

    pub(crate) async fn due(&mut self) {
        self.interval.tick().await;
    }

    pub(crate) async fn check(&mut self) -> Vec<Finding> {
        let (probe, project, data) = (self.probe.clone(), self.project.clone(), self.data.clone());
        let started = Instant::now();
        let measured = tokio::task::spawn_blocking(move || {
            (probe.measure_or_log(&project), probe.measure_or_log(&data))
        })
        .await;
        let reading = Reading {
            started,
            finished: Instant::now(),
        };
        let disks = match measured {
            Ok((Some(project), Some(data))) if project.id != data.id => {
                vec![(Role::Forge, data), (Role::Project, project)]
            }
            Ok((Some(only), _) | (None, Some(only))) => vec![(Role::Forge, only)],
            Ok((None, None)) => Vec::new(),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.display(),
                    data = %self.data.display(),
                    "read free disk space task: {error}"
                );
                Vec::new()
            }
        };
        let mut findings = Vec::new();
        for (role, disk) in disks {
            let stop_below = role.stop_below(self.stop_below.get(&disk.id).copied(), disk.free);
            self.stop_below.insert(disk.id, stop_below);
            if disk.free < stop_below {
                return vec![Finding::Full {
                    path: disk.path,
                    free: disk.free,
                }];
            }
            match disk.pressure {
                Pressure::Low(low) => findings.push(Finding::Low(Shortage {
                    disk: low,
                    reading,
                    free: disk.free,
                    stop_below,
                    role,
                    folder: disk.path,
                })),
                Pressure::Recovered(id) => findings.push(Finding::Recovered(id, reading)),
                Pressure::Stable => {}
            }
        }
        findings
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
    let consequence = match shortage.role {
        Role::Forge => "stops every thread using it.".to_owned(),
        Role::Project => format!(
            "stops every thread working on it, so files aren't left half-written. \
             Start with your project folder, {}.",
            shortage.folder.display()
        ),
    };
    format!(
        "<artisan_editor>\n\
         An Artisan Editor watchdog has interjected in your thread and {chosen}. \
         Resolve the following task:\n\n\
         {} has less than {} left ({} free). Below {}, Artisan Editor automatically \
         {consequence} Free up storage by deleting build outputs, caches and \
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
    if bytes == EXHAUSTED {
        return format!("{gib:.2} GiB");
    }
    format!("{gib:.1} GiB")
}
