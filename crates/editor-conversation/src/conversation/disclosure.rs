use super::fold::{self, Follows, Row, RowKey, WorkSection};
use super::shared::Shared;
use super::thread::ThreadView;
use artisan_api::{ItemId, RunId};
use editor_ui::motion::MotionCurve;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use web_time::Instant;

type Rows = Vec<(Row, u64)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Turning {
    #[default]
    Settled,
    Moving,
    InPlace,
}

#[derive(Debug, Default)]
pub struct DisclosureState {
    pub(crate) turning: Turning,
    toggle: Option<Toggle>,
    flights: BTreeMap<(RunId, Stretch), Flight>,
    pub(crate) disclosure_clips: HashMap<RowKey, RowClip>,
    disclosure_hidden: HashSet<ItemId>,
    disclosure_fractions: HashMap<RowKey, f32>,
    disclosure_gaps: HashMap<RowKey, f32>,
}

#[derive(Debug)]
struct Toggle {
    run: RunId,
    turn: Turn,
    at: Instant,
    shown: Shared<Rows>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Turn {
    Open,
    Close,
    Finish { folds: bool },
}

impl Turn {
    const fn opens(self) -> bool {
        matches!(self, Self::Open)
    }

    const fn moves_steps(self) -> bool {
        matches!(
            self,
            Self::Open | Self::Close | Self::Finish { folds: true }
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stretch {
    Steps(usize),
    Status,
}

#[derive(Debug)]
enum Members {
    Steps(HashSet<ItemId>),
    Status(RowKey),
}

impl Members {
    fn includes(&self, row: &Row) -> bool {
        match self {
            Self::Steps(steps) => row.member().is_some_and(|id| steps.contains(id)),
            Self::Status(key) => row.semantic().key() == *key,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct DisclosureFrame {
    pub(crate) refold: bool,
    pub(crate) changed: Vec<RowKey>,
    pub(crate) released: Vec<RowKey>,
}

const MAX_ROWS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowClip {
    pub(crate) height: f32,
    pub(crate) opacity: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RowDisclosure {
    pub clip: Option<RowClip>,
    pub fraction: Option<f32>,
    pub hidden: bool,
    pub gap: Option<f32>,
}

impl RowDisclosure {
    pub(crate) const fn deferred(self) -> bool {
        self.hidden && self.clip.is_none() && self.fraction.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chevron {
    Follows,
    Independent,
}

#[derive(Debug)]
enum Phase {
    AwaitingSteps,
    Moving {
        motion: Expansion,
        chevron: Chevron,
        shown: Option<f32>,
        landed: bool,
    },
}

#[derive(Debug)]
struct Flight {
    members: Members,
    follows: Follows,
    retained: Rows,
    keys: Vec<RowKey>,
    heights: HashMap<RowKey, f32>,
    phase: Phase,
}

#[derive(Clone, Copy, Debug)]
struct Expansion {
    open: bool,
    from: f32,
    velocity: f32,
    started: Instant,
}

impl Expansion {
    const fn new(open: bool, from: f32, started: Instant) -> Self {
        Self {
            open,
            from,
            velocity: 0.0,
            started,
        }
    }

    fn retarget(self, open: bool, now: Instant) -> Self {
        if open == self.open {
            return self;
        }
        let (from, velocity) = self.position(now).unwrap_or_else(|| (self.target(), 0.0));
        Self {
            open,
            from,
            velocity,
            started: now,
        }
    }

    const fn target(self) -> f32 {
        if self.open { 1.0 } else { 0.0 }
    }

    fn position(self, now: Instant) -> Option<(f32, f32)> {
        let travel = self.target() - self.from;
        let seconds = if self.open { 0.4 } else { 0.325 } * travel.abs().sqrt();
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        if elapsed >= seconds {
            return None;
        }
        let t = elapsed / seconds;
        let progress = t * t * t.mul_add(t.mul_add(3.0, -8.0), 6.0);
        let speed = 12.0 * t * (1.0 - t).powi(2) / seconds;
        let brake = (1.0 - elapsed / seconds.min(0.05)).max(0.0);
        let carry = self.velocity * brake;
        let position = (carry * elapsed).mul_add(brake, travel.mul_add(progress, self.from));
        let velocity = travel.mul_add(speed, carry * brake.mul_add(3.0, -2.0));
        Some((position.clamp(0.0, 1.0), velocity))
    }

    fn sample(self, now: Instant) -> Option<f32> {
        self.position(now).map(|(fraction, _)| fraction)
    }

    fn fraction(self, now: Instant) -> f32 {
        self.sample(now).unwrap_or_else(|| self.target())
    }
}

impl Phase {
    const fn moving(motion: Expansion, chevron: Chevron) -> Self {
        Self::Moving {
            motion,
            chevron,
            shown: None,
            landed: false,
        }
    }
}

impl Flight {
    fn opening(section: &WorkSection, at: Instant) -> Self {
        Self {
            members: Members::Steps(section.members.clone()),
            follows: section.follows.clone(),
            retained: Vec::new(),
            keys: Vec::new(),
            heights: HashMap::new(),
            phase: if section.awaits_steps() {
                Phase::AwaitingSteps
            } else {
                Phase::moving(Expansion::new(true, 0.0, at), Chevron::Follows)
            },
        }
    }

    fn closing(
        members: Members,
        follows: Follows,
        shown: &[(Row, u64)],
        row_heights: &HashMap<RowKey, f32>,
        at: Instant,
    ) -> Self {
        let mut flight = Self {
            members,
            follows,
            retained: Vec::new(),
            keys: Vec::new(),
            heights: HashMap::new(),
            phase: Phase::moving(Expansion::new(false, 1.0, at), Chevron::Follows),
        };
        let mut seen = HashSet::new();
        for (row, version) in shown {
            if !flight.members.includes(row) {
                continue;
            }
            let Some(height) = row_heights.get(&row.key()).copied() else {
                continue;
            };
            flight.heights.insert(row.key(), height);
            let semantic = row.semantic().clone();
            if seen.insert(semantic.key()) {
                flight.retained.push((semantic, *version));
            }
            if flight.heights.len() >= MAX_ROWS {
                break;
            }
        }
        flight
    }

    fn receive(&mut self, section: &WorkSection, now: Instant) {
        if matches!(self.phase, Phase::AwaitingSteps) && !section.awaits_steps() {
            self.members = Members::Steps(section.members.clone());
            self.phase = Phase::moving(Expansion::new(true, 0.0, now), Chevron::Independent);
        }
    }

    const fn is_open(&self) -> bool {
        match &self.phase {
            Phase::AwaitingSteps => true,
            Phase::Moving { motion, .. } => motion.open,
        }
    }

    const fn is_landed(&self) -> bool {
        matches!(self.phase, Phase::Moving { landed: true, .. })
    }

    fn arrange(&mut self, rows: &mut Rows) {
        if self.is_open() {
            self.retained = rows
                .iter()
                .filter(|(row, _)| self.members.includes(row))
                .take(MAX_ROWS)
                .cloned()
                .collect();
        } else if let Some(before) = rows.iter().rposition(|(row, _)| self.follows.is(row)) {
            let present: HashSet<_> = rows.iter().map(|(row, _)| row.key()).collect();
            let retained: Vec<_> = self
                .retained
                .iter()
                .filter(|(row, _)| !present.contains(&row.key()))
                .cloned()
                .collect();
            rows.splice((before + 1)..=before, retained);
        }
        self.keys = rows
            .iter()
            .filter(|(row, _)| self.members.includes(row))
            .take(MAX_ROWS)
            .map(|(row, _)| row.key())
            .collect();
    }

    fn estimated_height(&self) -> f32 {
        let (height, count) = self
            .keys
            .iter()
            .filter_map(|key| self.heights.get(key))
            .filter(|height| **height > 0.0)
            .fold((0.0, 0.0_f32), |(total, count), height| {
                (total + height, count + 1.0)
            });
        height / count.max(1.0)
    }

    fn clip_rows(&self, fraction: f32, clips: &mut HashMap<RowKey, RowClip>) {
        let estimate = self.estimated_height();
        let full: f32 = self
            .keys
            .iter()
            .map(|key| self.heights.get(key).copied().unwrap_or(estimate))
            .sum();
        let frontier = full * fraction;
        let mut top = 0.0;
        let mut measuring = false;
        for key in &self.keys {
            let measured = self.heights.get(key).copied();
            if measured.is_none() && top >= frontier {
                if measuring {
                    top += estimate;
                    continue;
                }
                measuring = true;
            }
            let height = measured.unwrap_or(estimate);
            let revealed = (frontier - top).clamp(0.0, height);
            let fade_distance = (1.75 * height).min(full - top).max(1.0);
            let clip = RowClip {
                height: revealed,
                opacity: MotionCurve::EaseInOut
                    .sample_f32(f64::from((frontier - top) / fade_distance)),
            };
            clips
                .entry(key.clone())
                .and_modify(|old| {
                    old.height = old.height.min(clip.height);
                    old.opacity = old.opacity.min(clip.opacity);
                })
                .or_insert(clip);
            top += height;
        }
    }
}

impl DisclosureState {
    #[must_use]
    pub fn active(&self) -> bool {
        self.flights
            .values()
            .any(|flight| matches!(flight.phase, Phase::Moving { .. }))
    }

    pub(crate) fn toggle(&mut self, shown: Shared<Rows>, run: RunId, turn: Turn, at: Instant) {
        self.toggle = Some(Toggle {
            run,
            turn,
            at,
            shown,
        });
    }

    pub(crate) fn moving(&self) -> bool {
        self.toggle.is_some() || !self.flights.is_empty()
    }

    pub(crate) fn runs(&self) -> BTreeSet<RunId> {
        self.toggle
            .iter()
            .map(|toggle| &toggle.run)
            .chain(self.flights.keys().map(|(run, _)| run))
            .cloned()
            .collect()
    }

    pub(crate) fn arrange(
        &mut self,
        mut rows: Rows,
        sections: &[WorkSection],
        row_heights: &HashMap<RowKey, f32>,
        now: Instant,
    ) -> Rows {
        if let Some(toggle) = self.toggle.take() {
            for section in sections
                .iter()
                .filter(|section| section.run == toggle.run && toggle.turn.moves_steps())
            {
                self.turn(section, &toggle, row_heights);
            }
            if matches!(toggle.turn, Turn::Finish { .. }) {
                self.dismiss_status(&toggle, row_heights);
            }
        }
        for section in sections {
            if let Some(flight) = self
                .flights
                .get_mut(&(section.run.clone(), Stretch::Steps(section.segment)))
            {
                flight.receive(section, now);
            }
        }
        for flight in self.flights.values_mut() {
            flight.arrange(&mut rows);
        }
        rows
    }

    fn turn(&mut self, section: &WorkSection, toggle: &Toggle, row_heights: &HashMap<RowKey, f32>) {
        use std::collections::btree_map::Entry;
        match self
            .flights
            .entry((section.run.clone(), Stretch::Steps(section.segment)))
        {
            Entry::Vacant(entry) => {
                entry.insert(if toggle.turn.opens() {
                    Flight::opening(section, toggle.at)
                } else {
                    Flight::closing(
                        Members::Steps(section.members.clone()),
                        section.follows.clone(),
                        &toggle.shown,
                        row_heights,
                        toggle.at,
                    )
                });
            }
            Entry::Occupied(mut entry) => match &mut entry.get_mut().phase {
                Phase::Moving { motion, landed, .. } => {
                    *motion = motion.retarget(toggle.turn.opens(), toggle.at);
                    *landed = false;
                }
                Phase::AwaitingSteps if toggle.turn.opens() => {}
                Phase::AwaitingSteps => {
                    entry.remove();
                }
            },
        }
    }

    fn dismiss_status(&mut self, toggle: &Toggle, row_heights: &HashMap<RowKey, f32>) {
        let status = Row::Status(toggle.run.clone()).key();
        let Some((last, _)) = toggle
            .shown
            .iter()
            .position(|(row, _)| row.semantic().key() == status)
            .and_then(|index| toggle.shown.get(index.checked_sub(1)?))
        else {
            return;
        };
        self.flights.insert(
            (toggle.run.clone(), Stretch::Status),
            Flight::closing(
                Members::Status(status),
                Follows::Row(last.semantic().key()),
                &toggle.shown,
                row_heights,
                toggle.at,
            ),
        );
    }

    pub(crate) fn advance_disclosures(
        &mut self,
        rows: &[(Row, u64)],
        row_heights: &HashMap<RowKey, f32>,
        view: Option<(&ThreadView, &fold::Turns)>,
        now: Instant,
        reduce_motion: bool,
    ) -> DisclosureFrame {
        if self.flights.is_empty() && self.disclosure_clips.is_empty() {
            return DisclosureFrame::default();
        }
        let mut refold = false;
        let mut released = Vec::new();
        self.flights.retain(|_, flight| {
            let done = reduce_motion || flight.is_landed();
            if done {
                refold = true;
                released.append(&mut flight.keys);
                released.extend(std::mem::take(&mut flight.heights).into_keys());
            }
            !done
        });
        let mut clips: HashMap<RowKey, RowClip> = HashMap::new();
        let mut hidden = HashSet::new();
        let mut fractions = HashMap::new();
        let mut gaps = HashMap::new();
        for ((run, stretch), flight) in &mut self.flights {
            let Phase::Moving {
                motion, chevron, ..
            } = &flight.phase
            else {
                continue;
            };
            let fraction = motion.fraction(now);
            if *stretch != Stretch::Status && *chevron == Chevron::Follows {
                fractions.insert(RowKey::Work(run.clone(), 0), fraction);
            }
            if motion.open {
                for key in &flight.keys {
                    if let Some(height) = row_heights.get(key) {
                        flight.heights.insert(key.clone(), *height);
                    }
                }
            }
            if let Some((key, gap)) = trailing_gap(view, rows, flight, fraction) {
                gaps.insert(key, gap);
            }
            if let Members::Steps(steps) = &flight.members {
                hidden.extend(steps.iter().cloned());
            }
            flight.clip_rows(fraction, &mut clips);
        }
        let changed: HashSet<_> = {
            let old = &self.disclosure_clips;
            old.keys()
                .chain(clips.keys())
                .filter(|key| old.get(*key) != clips.get(*key))
                .cloned()
                .collect()
        };
        let respaced: Vec<_> = {
            let old = &self.disclosure_gaps;
            old.keys()
                .chain(gaps.keys())
                .filter(|key| old.get(*key) != gaps.get(*key))
                .cloned()
                .collect()
        };
        let respacing = respaced.iter().any(|key| gaps.contains_key(key));
        for flight in self.flights.values_mut() {
            let still = !respacing && !flight.keys.iter().any(|key| changed.contains(key));
            if let Phase::Moving {
                motion,
                shown,
                landed,
                ..
            } = &mut flight.phase
            {
                let target = Some(motion.target());
                let fraction = Some(motion.fraction(now));
                *landed = still && fraction == target && *shown == target;
                *shown = fraction;
            }
        }
        self.disclosure_clips = clips;
        self.disclosure_gaps = gaps;
        self.disclosure_hidden = hidden;
        self.disclosure_fractions = fractions;
        released.extend(changed.iter().cloned());
        DisclosureFrame {
            refold,
            changed: changed.into_iter().chain(respaced).collect(),
            released,
        }
    }
    pub(crate) fn has_row_disclosures(&self) -> bool {
        !self.disclosure_clips.is_empty()
            || !self.disclosure_hidden.is_empty()
            || !self.disclosure_fractions.is_empty()
            || !self.disclosure_gaps.is_empty()
    }

    pub(crate) fn row_disclosure(&self, row: &Row) -> RowDisclosure {
        let key = row.key();
        RowDisclosure {
            clip: self.disclosure_clips.get(&key).copied(),
            fraction: self.disclosure_fractions.get(&key).copied(),
            hidden: row
                .member()
                .is_some_and(|id| self.disclosure_hidden.contains(id)),
            gap: self.disclosure_gaps.get(&key).copied(),
        }
    }
}

#[expect(
    clippy::float_cmp,
    reason = "both gaps come from the same spacing table; only an exact match means no motion"
)]
fn trailing_gap(
    view: Option<(&ThreadView, &fold::Turns)>,
    rows: &[(Row, u64)],
    flight: &Flight,
    fraction: f32,
) -> Option<(RowKey, f32)> {
    let (view, turns) = view?;
    let first = rows
        .iter()
        .position(|(row, _)| flight.members.includes(row))?;
    let last = rows
        .iter()
        .rposition(|(row, _)| flight.members.includes(row))?;
    let before = &rows[first.checked_sub(1)?];
    let trailing = rows.get(last + 1)?;
    let closed = fold::gap(view, turns, &[before.clone(), trailing.clone()], 1);
    let open = fold::gap(view, turns, &rows[last..=last + 1], 1);
    (closed != open).then(|| (trailing.0.key(), (open - closed).mul_add(fraction, closed)))
}

#[cfg(test)]
#[path = "../../tests/conversation/disclosure.rs"]
mod tests;
