use super::host::Shell;
use crate::sidebar::list::{RowState, row_state};
use aqua::UiApp;
use aqua_protocol::Instant;
use artisan_api::{RunStatus, ThreadId, daemon::Avatar};
use editor_ui::companion::{Pose, Studio};
use std::{
    f32::consts::{PI, TAU},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Companion {
    studio: Studio,
    mode: Mode,
    pub(super) grooving: bool,
    working: Option<(crate::core::HostId, ThreadId)>,
    since: f64,
    preview: Option<f64>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    listener: Audio,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[derive(Default)]
enum Audio {
    #[default]
    Off,
    Live(editor_audio::groove::Listener),
    Failed,
}

#[derive(Default, PartialEq, Clone, Copy)]
enum Mode {
    #[default]
    Idle,
    Working,
    Question,
    Done,
    Sleep,
}

fn activity(shell: &Shell, working: &mut Option<(crate::core::HostId, ThreadId)>) -> Mode {
    let Some(host) = shell.core.daemon_host() else {
        return Mode::Idle;
    };
    if host.settings.daemon_profile().paused {
        return Mode::Sleep;
    }
    let focus = shell.core.active_host().and_then(|machine| {
        shell
            .core
            .workspace_screen()
            .thread()
            .and_then(|id| machine.threads.get(id))
            .filter(|chat| chat.is_daemon() && !chat.project_id.is_scratch())
            .map(|chat| (&machine.id, &chat.project_id))
    });
    let mut active = None;
    for machine in shell
        .core
        .hosts()
        .map(|(_, host)| host)
        .filter(|machine| machine.switch(crate::core::HostSwitch::Daemon))
    {
        for thread in machine.threads.values().filter(|thread| {
            !thread.archived
                && (thread.is_daemon() || thread.is_drone())
                && focus.is_none_or(|scope| scope == (&machine.id, &thread.project_id))
        }) {
            match row_state(machine, thread) {
                RowState::Waiting => return Mode::Question,
                RowState::Working => active = Some((&machine.id, &thread.id)),
                RowState::Idle | RowState::Parked | RowState::Unread | RowState::Failed => {}
            }
        }
    }
    if let Some((machine, id)) = active {
        if working
            .as_ref()
            .is_none_or(|(h, t)| h != machine || t != id)
        {
            *working = Some((machine.clone(), id.clone()));
        }
        Mode::Working
    } else {
        Mode::Idle
    }
}

fn smooth(x: f32) -> f32 {
    let t = x.clamp(0., 1.);
    t * t * 2.0f32.mul_add(-t, 3.)
}

fn pose(mode: Mode, t: f32) -> Pose {
    let mut p = Pose::default();
    match mode {
        Mode::Working => {
            let thinking = smooth(t / 0.28) * (1. - smooth((t - 0.62) / 0.38));
            let phase = (t - 0.62).max(0.) * TAU / 1.68;
            let working = smooth((t - 0.62) / 0.38);
            p.lift = 0.027 * (1. - (phase * 2.).cos());
            p.squash = 0.055 * (phase * 2.).cos() * working;
            p.lean = 0.16f32.mul_add(-thinking, 0.105 * phase.sin());
            p.shift = 0.048 * (phase - 0.2).sin() * working;
            p.turn = 0.48 * (phase + 0.3).sin() * working;
            p.blink = (-((t % 3.36 - 1.45) * 14.).powi(2)).exp();
        }
        Mode::Question => {
            p.lean = 0.19 * smooth(t * 3.);
            p.lift = 0.035 * smooth(t * 4.);
        }
        Mode::Done => {
            p.turn = TAU * smooth((t - 0.08) / 0.76);
            p.lift = 0.11 * (PI * smooth(t / 0.94)).sin();
            p.squash = 0.12 * (-((t - 0.88) * 12.).powi(2)).exp();
        }
        Mode::Sleep => {
            p.blink = smooth(t * 2.);
            p.lean = -0.12 * p.blink;
            p.squash = 0.04 * p.blink;
        }
        Mode::Idle => {}
    }
    p
}

impl Companion {
    pub(super) fn prepare(&mut self, shell: &Shell) {
        let shape = shell
            .core
            .daemon_host()
            .map(|h| h.settings.daemon_profile())
            .filter(|p| p.avatar == Avatar::Studio)
            .map(|p| p.appearance);
        if let Err(error) = self.studio.bind(shell.images(), shape) {
            tracing::warn!(error=%diagnostics::chain(&error),"loading Daemon portrait");
        }
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    fn music(&mut self, enabled: bool) -> Option<Pose> {
        if !enabled {
            self.listener = Audio::Off;
            return None;
        }
        if matches!(self.listener, Audio::Off) {
            self.listener = match editor_audio::groove::Listener::start() {
                Ok(stream) => Audio::Live(stream),
                Err(error) => {
                    tracing::warn!(%error,"starting Groove");
                    Audio::Failed
                }
            };
        }
        let Audio::Live(stream) = &mut self.listener else {
            return None;
        };
        let b = match stream.poll() {
            Ok(b) => b,
            Err(error) => {
                tracing::warn!(error=%diagnostics::chain(&error),"listening for Groove");
                self.listener = Audio::Failed;
                return None;
            }
        };
        if b.energy < 0.015 {
            return None;
        }
        Some(Self::dance(b.phase, b.energy, b.accent))
    }

    pub(super) fn failed(&self) -> bool {
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        {
            matches!(self.listener, Audio::Failed)
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            false
        }
    }

    fn dance(phase: f32, energy: f32, accent: f32) -> Pose {
        let energy = 0.6f32.mul_add(energy, 0.4);
        let swing = PI * phase;
        let down = (TAU * (phase - 0.045)).cos();
        Pose {
            lean: 0.255 * energy * (swing - 0.55).cos(),
            shift: 0.068 * energy * (swing - 0.23).cos(),
            lift: energy * 0.023f32.mul_add(-accent, 0.065f32.mul_add(-down, 0.045)),
            squash: energy * 0.035f32.mul_add(accent, 0.065 * down),
            blink: energy * smooth((phase - 11.) * 8.) * smooth((11.4 - phase) * 8.),
            turn: 0.,
        }
    }

    pub(super) fn step(
        &mut self,
        shell: &Shell,
        ui: &mut UiApp,
        reduced: bool,
        at: Instant,
    ) -> Option<Instant> {
        let now = at.as_secs_f64();
        let failed = self.failed();
        let active = !reduced
            && shell.entry.workspace().is_some()
            && shell
                .core
                .daemon_host()
                .is_some_and(|h| h.settings.daemon_profile().avatar == Avatar::Studio);
        let mut mode = if active {
            activity(shell, &mut self.working)
        } else {
            Mode::Idle
        };
        let completed = mode == Mode::Idle
            && self.mode == Mode::Working
            && self.working.take().is_some_and(|(machine, id)| {
                shell
                    .core
                    .host(&machine)
                    .and_then(|host| host.runs.get(&id))
                    .is_some_and(|run| run.status() == RunStatus::Done)
            });
        if active
            && mode == Mode::Idle
            && (completed || self.mode == Mode::Done && now - self.since < 1.12)
        {
            mode = Mode::Done;
        }
        if self.mode != mode {
            self.mode = mode;
            self.since = now;
        }
        let elapsed = crate::measure::narrow(now - self.since);
        let listening =
            active && shell.core.settings().preferences().daemon_groove.on() && mode != Mode::Sleep;
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        let groove = self.music(listening);
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        let groove: Option<Pose> = None;
        if shell
            .entry
            .workspace()
            .is_some_and(|w| w.settings.take_groove_preview())
        {
            self.preview = Some(now);
        }
        if !active
            || !matches!(
                shell.core.screen(),
                crate::core::Screen::Settings(crate::core::SettingsPage::Daemon)
            )
            || self.preview.is_some_and(|start| now - start > 6.)
        {
            self.preview = None;
        }
        self.grooving = groove.is_some() && mode == Mode::Idle;
        let frame = if let Some(start) = self.preview {
            let t = crate::measure::narrow(now - start);
            Self::dance(t * 124. / 60., smooth(t * 4.) * smooth((6. - t) * 4.), 0.35)
        } else if mode == Mode::Idle {
            groove.unwrap_or_else(|| pose(mode, elapsed))
        } else {
            pose(mode, elapsed)
        };
        self.studio.animate(ui, frame);
        let moving = self.preview.is_some()
            || match mode {
                Mode::Working | Mode::Done => true,
                Mode::Sleep | Mode::Question => elapsed < 0.55,
                Mode::Idle => groove.is_some(),
            };
        if failed != self.failed() {
            Some(at)
        } else if moving {
            Some(at + Duration::from_millis(16))
        } else if listening && !self.failed() {
            Some(at + Duration::from_millis(100))
        } else {
            None
        }
    }
}
