use super::{HostChange, HostCompletion, HostData, HostEvent, HostMessage};
use crate::core::ConnectionStatus;
use crate::core::client::{ForgeFault, Outdated};
use crate::core::hosts::{self, HostKind};
use crate::core::runtime::AbortOnDropHandle;
use std::time::Duration;
use web_time::Instant;

const HUNG_BEFORE_RESTART: Duration = Duration::from_secs(60);
const BETWEEN_RECOVERIES: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::core) enum WslTarget {
    #[default]
    None,
    Distro(String),
    Default,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WslMachine {
    Stopped,
    Running,
    Hung { since: Instant },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WslRecovery {
    Idle,
    Starting,
    Restarting,
    Failed(crate::core::Problem),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WslStatus {
    pub distro: String,
    pub machine: WslMachine,
    pub recovery: WslRecovery,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outage {
    WslHung { distro: String },
    WslStopped { distro: String },
    ForgeStopped { restarting: bool },
    ForgeStalled,
    MachineOffline { machine: String },
    MachineRemoved { machine: String },
    OverQuota { machine: String },
    Unauthorized,
    Incompatible(Outdated),
}

#[derive(Clone, Copy, Debug)]
enum Remedy {
    Start,
    Restart,
}

impl HostData {
    pub(crate) fn set_pairing(&mut self, kind: &HostKind, address: &str) {
        self.locate_forge(kind, address);
        self.remote = matches!(kind, HostKind::Remote | HostKind::Account { .. })
            && !hosts::is_loopback(address);
        self.wsl_target = match kind {
            HostKind::Wsl { distro } => WslTarget::Distro(distro.clone()),
            HostKind::Local | HostKind::Remote if cfg!(windows) && hosts::is_loopback(address) => {
                WslTarget::Default
            }
            HostKind::Local | HostKind::Remote | HostKind::Account { .. } => WslTarget::None,
        };
    }
    pub(super) fn learn_wsl_distro(&mut self, distro: Option<&str>) {
        let Some(distro) = distro else {
            return;
        };
        if self.wsl_target == WslTarget::None
            || self.wsl_target == WslTarget::Distro(distro.to_owned())
        {
            return;
        }
        self.wsl_target = WslTarget::Distro(distro.to_owned());
        self.pending_events.push(HostEvent::WslDistro {
            distro: distro.to_owned(),
        });
    }
    pub(super) fn wsl_connection_changed(&mut self) {
        if self.wsl_target == WslTarget::None {
            return;
        }
        if self.is_live() {
            self.wsl = None;
            self.wsl_probe = None;
            self.wsl_attempted = None;
            self.keep_wsl_awake();
        } else if matches!(self.status, ConnectionStatus::Offline { .. }) {
            self.probe_wsl();
        }
    }
    fn keep_wsl_awake(&mut self) {
        let WslTarget::Distro(distro) = &self.wsl_target else {
            return;
        };
        if let Some(awake) = &mut self.wsl_awake
            && awake.is_awake()
        {
            return;
        }
        self.wsl_awake = self
            .wsl_control
            .keep_awake(distro)
            .inspect_err(|error| {
                tracing::warn!(
                    "couldn't keep {distro} awake: {}",
                    ::diagnostics::chain(error)
                );
            })
            .ok();
    }
    fn probe_wsl(&mut self) {
        if self.wsl_probe.is_some() {
            return;
        }
        self.wsl_generation = self.wsl_generation.wrapping_add(1);
        let generation = self.wsl_generation;
        let target = self.wsl_target.clone();
        let named = match &target {
            WslTarget::Distro(name) => Some(name.clone()),
            WslTarget::Default | WslTarget::None => None,
        };
        let sender = self.delivery.sender().map(HostMessage::completion);
        let probe = self.wsl_control.probe(named);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = probe.await;
            sender
                .offer(HostCompletion::WslProbe(generation, target, result))
                .await;
        });
        self.wsl_probe = Some(AbortOnDropHandle::new(task));
    }
    pub(super) fn finish_wsl_probe(
        &mut self,
        generation: u64,
        target: &WslTarget,
        result: Result<hosts::WslProbe, hosts::WslStateError>,
    ) -> bool {
        if generation != self.wsl_generation {
            return false;
        }
        self.wsl_probe = None;
        if self.is_live() {
            return false;
        }
        let probe = match result {
            Ok(probe) => probe,
            Err(error) => {
                tracing::warn!(
                    "couldn't read WSL's state: {}",
                    ::diagnostics::chain(&error)
                );
                return false;
            }
        };
        let found = probe.distros.into_iter().find(|distro| match target {
            WslTarget::Distro(name) => &distro.name == name,
            WslTarget::Default => distro.default,
            WslTarget::None => false,
        });
        let now = self.clock.now();
        let previous = self.wsl.take();
        let status = found.map(|distro| {
            let machine = match (distro.running, probe.responsive) {
                (false, _) => WslMachine::Stopped,
                (true, Some(false)) => WslMachine::Hung {
                    since: match previous.as_ref().map(|wsl| &wsl.machine) {
                        Some(WslMachine::Hung { since }) => *since,
                        Some(WslMachine::Stopped | WslMachine::Running) | None => now,
                    },
                },
                (true, Some(true) | None) => WslMachine::Running,
            };
            WslStatus {
                distro: distro.name,
                machine,
                recovery: previous
                    .as_ref()
                    .map_or(WslRecovery::Idle, |wsl| wsl.recovery.clone()),
            }
        });
        let changed = previous != status;
        self.wsl = status;
        self.recover();
        changed
    }
    fn remedy(&self, now: Instant) -> Option<Remedy> {
        let wsl = self.wsl.as_ref()?;
        if self.wsl_start.is_some()
            || self
                .wsl_attempted
                .is_some_and(|at| now.saturating_duration_since(at) < BETWEEN_RECOVERIES)
        {
            return None;
        }
        match (&wsl.machine, self.last_fault) {
            (WslMachine::Stopped, _) | (WslMachine::Running, Some(ForgeFault::Unreachable)) => {
                Some(Remedy::Start)
            }
            (WslMachine::Hung { since }, _)
                if now.saturating_duration_since(*since) >= HUNG_BEFORE_RESTART =>
            {
                Some(Remedy::Restart)
            }
            (WslMachine::Hung { .. } | WslMachine::Running, _) => None,
        }
    }
    fn recover(&mut self) {
        if self.is_live() {
            return;
        }
        let now = self.clock.now();
        let Some(remedy) = self.remedy(now) else {
            return;
        };
        let wsl = self
            .wsl
            .as_mut()
            .expect("invariant: a remedy is only chosen for a known WSL distro");
        wsl.recovery = match remedy {
            Remedy::Start => WslRecovery::Starting,
            Remedy::Restart => WslRecovery::Restarting,
        };
        let distro = wsl.distro.clone();
        tracing::info!(host = %self.id, distro, ?remedy, "recovering Forge in WSL");
        self.wsl_attempted = Some(now);
        if self.wsl_target == WslTarget::Default {
            self.wsl_target = WslTarget::Distro(distro.clone());
        }
        if matches!(remedy, Remedy::Start) {
            self.keep_wsl_awake();
        } else {
            self.wsl_awake = None;
        }
        self.pending_events.changed(HostChange::Wsl);
        let sender = self.delivery.sender().map(HostMessage::completion);
        let recover = match remedy {
            Remedy::Start => {
                let start = self.wsl_control.start_forge(distro.clone());
                futures::FutureExt::boxed(async move {
                    start.await.map_err(hosts::RecoverWslError::Start)
                })
            }
            Remedy::Restart => self.wsl_control.restart_forge(distro.clone()),
        };
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = recover.await;
            sender
                .offer(HostCompletion::WslStarted(distro, result))
                .await;
        });
        self.wsl_start = Some(AbortOnDropHandle::new(task));
    }
    pub(super) fn finish_wsl_start(
        &mut self,
        distro: &str,
        result: Result<(), hosts::RecoverWslError>,
    ) {
        self.wsl_start = None;
        let recovered = result.is_ok();
        let recovery = match result {
            Ok(()) => WslRecovery::Idle,
            Err(error) => {
                self.wsl_awake = None;
                tracing::warn!(
                    host = %self.id,
                    distro,
                    "couldn't recover Forge in WSL: {}",
                    ::diagnostics::chain(&error)
                );
                WslRecovery::Failed(crate::core::Problem::caused_by(
                    "Couldn't start Forge in WSL.",
                    &error,
                ))
            }
        };
        if let Some(wsl) = &mut self.wsl {
            wsl.recovery = recovery;
        }
        if recovered {
            self.keep_wsl_awake();
        }
        self.retry_now();
        self.probe_wsl();
    }
    pub(crate) const fn removed_from_account(&self) -> bool {
        matches!(
            self.status,
            ConnectionStatus::Offline {
                fault: Some(ForgeFault::Removed),
                ..
            }
        )
    }
    #[must_use]
    pub fn outage(&self) -> Option<Outage> {
        let fault = match &self.status {
            ConnectionStatus::Live => return None,
            ConnectionStatus::Offline { fault, .. } => {
                Some(fault.unwrap_or(ForgeFault::Unreachable))
            }
            ConnectionStatus::Connecting | ConnectionStatus::Reconnecting { .. } => self.last_fault,
        }?;
        match fault {
            ForgeFault::Unauthorized => return Some(Outage::Unauthorized),
            ForgeFault::Incompatible(outdated) => return Some(Outage::Incompatible(outdated)),
            ForgeFault::Removed => {
                return Some(Outage::MachineRemoved {
                    machine: self.name.clone(),
                });
            }
            ForgeFault::OverQuota => {
                return Some(Outage::OverQuota {
                    machine: self.name.clone(),
                });
            }
            ForgeFault::Unreachable
            | ForgeFault::Unresponsive
            | ForgeFault::Unrecognised
            | ForgeFault::Unreadable
            | ForgeFault::TooLarge
            | ForgeFault::Failed => {}
        }
        let unanswered = fault == ForgeFault::Unresponsive;
        let restartable = fault == ForgeFault::Unreachable;
        if let Some(wsl) = &self.wsl {
            return Some(match (&wsl.machine, &wsl.recovery) {
                (_, WslRecovery::Restarting) | (WslMachine::Hung { .. }, _) => Outage::WslHung {
                    distro: wsl.distro.clone(),
                },
                (WslMachine::Stopped, _) => Outage::WslStopped {
                    distro: wsl.distro.clone(),
                },
                (WslMachine::Running, _) if unanswered => Outage::ForgeStalled,
                (WslMachine::Running, recovery) => Outage::ForgeStopped {
                    restarting: restartable || *recovery == WslRecovery::Starting,
                },
            });
        }
        Some(match (self.remote, unanswered) {
            (_, true) => Outage::ForgeStalled,
            (true, false) => Outage::MachineOffline {
                machine: self.name.clone(),
            },
            (false, false) => Outage::ForgeStopped {
                restarting: restartable && self.wsl_target != WslTarget::None,
            },
        })
    }
    pub fn status_line(&self) -> Option<&'static str> {
        match &self.status {
            ConnectionStatus::Live => None,
            ConnectionStatus::Connecting | ConnectionStatus::Reconnecting { .. } => {
                Some("Connecting…")
            }
            ConnectionStatus::Offline { .. } => Some(match self.outage() {
                Some(Outage::ForgeStalled) => "Forge not responding",
                Some(Outage::WslHung { .. }) => "WSL not responding",
                Some(Outage::WslStopped { .. }) => "WSL stopped",
                Some(Outage::ForgeStopped { .. }) => "Forge stopped",
                Some(
                    Outage::MachineOffline { .. }
                    | Outage::MachineRemoved { .. }
                    | Outage::OverQuota { .. }
                    | Outage::Unauthorized
                    | Outage::Incompatible(_),
                )
                | None => "Offline",
            }),
        }
    }
}
