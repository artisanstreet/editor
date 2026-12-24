#![expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "sample counts, lags and packed beats stay far below the precision of an f32"
)]

use crossbeam_channel::{Sender, bounded};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
#[path = "groove/pulse.rs"]
mod monitor;
#[cfg(any(windows, target_os = "macos"))]
#[path = "groove/device.rs"]
mod monitor;

#[derive(Default, Clone, Copy, Debug)]
pub struct Beat {
    pub phase: f32,
    pub energy: f32,
    pub accent: f32,
}

#[derive(Debug)]
pub struct Detector {
    rate: u32,
    clock: u32,
    low: f32,
    high: f32,
    gains: [f32; 2],
    bands: [f32; 3],
    previous: [f32; 3],
    flux: [f32; 640],
    head: usize,
    ticks: usize,
    period: f32,
    beat: Beat,
    since_attack: usize,
    average: f32,
}

impl Detector {
    pub fn new(rate: u32) -> Self {
        let coefficient = |hz: f32| 1. - (-std::f32::consts::TAU * hz / rate as f32).exp();
        Self {
            rate,
            clock: 0,
            low: 0.,
            high: 0.,
            gains: [coefficient(145.), coefficient(2300.)],
            bands: [0.; 3],
            previous: [0.; 3],
            flux: [0.; 640],
            head: 0,
            ticks: 0,
            period: 50.,
            beat: Beat::default(),
            since_attack: 1000,
            average: 0.,
        }
    }

    pub fn sample(&mut self, x: f32) -> Option<Beat> {
        self.low = self.gains[0].mul_add(x - self.low, self.low);
        self.high = self.gains[1].mul_add(x - self.high, self.high);
        self.bands[0] = self.low.mul_add(self.low, self.bands[0]);
        self.bands[1] += (x - self.high).powi(2);
        self.bands[2] = x.mul_add(x, self.bands[2]);
        self.clock += 100;
        if self.clock < self.rate {
            return None;
        }
        self.clock -= self.rate;
        let mut attack = 0.;
        let loudness = (self.bands[2] * 100. / self.rate as f32).sqrt();
        for (band, previous) in self.bands.iter_mut().zip(&mut self.previous) {
            let v = (48. * (*band * 100. / self.rate as f32).sqrt()).ln_1p();
            attack += (v - *previous - 0.05).max(0.);
            *previous = v.max(v.mul_add(0.24, *previous * 0.76));
            *band = 0.;
        }
        self.average = 0.055f32.mul_add(attack - self.average, self.average);
        let onset = 1.3f32.mul_add(-self.average, attack).clamp(0., 3.);
        self.head = (self.head + 1) % self.flux.len();
        self.flux[self.head] = onset;
        self.ticks += 1;
        self.since_attack = self.since_attack.saturating_add(1);
        if self.ticks >= 140 && self.ticks % 40 == 0 && loudness > 0.001 {
            self.track();
        }
        self.beat.phase = (self.beat.phase + 1. / self.period) % 16.;
        self.beat.accent *= 0.86;
        if loudness > 0.001 && onset > 0.17 && self.since_attack > 10 {
            let delta = self.beat.phase.round() - self.beat.phase;
            if self.since_attack > 100 {
                self.beat.phase = self.beat.phase.round() % 16.;
            } else if delta.abs() < 0.23 {
                self.beat.phase = delta.mul_add(0.3, self.beat.phase);
            }
            self.since_attack = 0;
            self.beat.accent = onset.min(1.);
        }
        let target = if self.since_attack < 85 && loudness > 0.0006 {
            (loudness * 8.).sqrt().clamp(0.35, 1.)
        } else {
            0.
        };
        self.beat.energy = (target - self.beat.energy)
            .mul_add(if target > 0. { 0.13 } else { 0.045 }, self.beat.energy);
        Some(self.beat)
    }

    fn track(&mut self) {
        let n = self.ticks.min(640);
        let mut history = [0.; 640];
        for (i, v) in history[..n].iter_mut().enumerate() {
            let j = self.head + 640 - i;
            *v = 0.64f32.mul_add(
                self.flux[(j + 1) % 640] + self.flux[(j - 1) % 640],
                self.flux[j % 640],
            );
        }
        let mut correlations = [0.; 342];
        for lag in 32..=340.min(n / 2) {
            let (mut xy, mut xx, mut yy) = (0., 0., 0.);
            for (&x, &y) in history[lag..n].iter().zip(history.iter()) {
                xy = f32::mul_add(x, y, xy);
                xx = f32::mul_add(x, x, xx);
                yy = f32::mul_add(y, y, yy);
            }
            correlations[lag] = xy / f32::mul_add(xx, yy, 0.00001).sqrt();
        }
        let mut best = 0.23;
        let mut period = self.period;
        for half_steps in 64..=170 {
            let lag = half_steps as f32 * 0.5;
            let at = |multiplier: f32| {
                let offset = lag * multiplier;
                let i = offset as usize;
                offset
                    .fract()
                    .mul_add(correlations[i + 1] - correlations[i], correlations[i])
            };
            let prior = if (lag - self.period).abs() < 1.2 {
                0.064
            } else {
                0.
            };
            let tempo_weight = if lag > 75. { 0.78 } else { 1. };
            let score = f32::mul_add(
                tempo_weight,
                0.15f32.mul_add(
                    at(4.),
                    0.19f32.mul_add(at(3.), 0.30f32.mul_add(at(2.), 0.36 * at(1.))),
                ),
                prior,
            );
            if score > best {
                best = score;
                period = lag;
            }
        }
        if period < 38. {
            period *= 2.;
        }
        self.period = period;
    }
}

#[derive(Default, Debug)]
struct Signal(AtomicU32);

impl Signal {
    fn push(&self, beat: Beat) {
        let value = ((beat.phase * 4095.) as u32) << 16
            | ((beat.energy * 255.) as u32) << 8
            | (beat.accent * 255.) as u32;
        self.0.store(value, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub struct Listener {
    signal: Arc<Signal>,
    stop: Sender<()>,
    last: (u32, Instant),
    worker: Option<std::thread::JoinHandle<Result<(), monitor::Error>>>,
}

impl Listener {
    pub fn start() -> Result<Self, std::io::Error> {
        let (stop, rx) = bounded(1);
        let signal = Arc::new(Signal::default());
        let output = Arc::clone(&signal);
        let worker = std::thread::Builder::new()
            .name("groove".into())
            .spawn(move || monitor::run(output, &rx))?;
        Ok(Self {
            signal,
            stop,
            last: (0, Instant::now()),
            worker: Some(worker),
        })
    }

    pub fn poll(&mut self) -> Result<Beat, monitor::Error> {
        if self
            .worker
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
        {
            self.worker
                .take()
                .expect("invariant: finished Groove worker exists")
                .join()
                .expect("invariant: Groove worker did not panic")?;
        }
        let word = self.signal.0.load(Ordering::Relaxed);
        if word != self.last.0 {
            self.last = (word, Instant::now());
        }
        let fade = self
            .last
            .1
            .elapsed()
            .saturating_sub(Duration::from_millis(80))
            .as_secs_f32()
            .mul_add(-3., 1.)
            .max(0.);
        Ok(Beat {
            phase: (word >> 16) as f32 / 4095.,
            energy: fade * ((word >> 8) & 255) as f32 / 255.,
            accent: fade * (word & 255) as f32 / 255.,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if self.stop.try_send(()) == Err(crossbeam_channel::TrySendError::Full(())) {
            unreachable!("invariant: Groove is stopped only once")
        }
    }
}

#[cfg(test)]
#[path = "../tests/groove.rs"]
mod tests;
