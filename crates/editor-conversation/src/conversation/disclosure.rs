use super::fold::{self, Row, RowKey};
use super::thread::ThreadView;
use artisan_api::ItemId;
use editor_ui::motion::MotionCurve;
use std::collections::{BTreeMap, HashMap, HashSet};
use web_time::Instant;

#[derive(Debug, Default)]
pub struct DisclosureState {
    pub disclosures: BTreeMap<RowKey, Flight>,
    pub disclosure_clips: HashMap<RowKey, RowClip>,
    pub disclosure_hidden: HashSet<ItemId>,
    pub disclosure_fractions: HashMap<RowKey, f32>,
    pub disclosure_gaps: HashMap<RowKey, f32>,
}

#[derive(Debug, Default)]
pub struct DisclosureFrame {
    pub active: bool,
    pub refold: bool,
    pub changed: Vec<RowKey>,
    pub released: Vec<RowKey>,
}

const MAX_FLIGHTS: usize = 8;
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

#[derive(Debug)]
pub struct Flight {
    members: HashSet<ItemId>,
    retained: Vec<(Row, u64)>,
    keys: Vec<RowKey>,
    heights: HashMap<RowKey, f32>,
    motion: Expansion,
    landed: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Expansion {
    open: bool,
    from: f32,
    velocity: f32,
    started: Instant,
}

impl Expansion {
    pub(crate) const fn new(open: bool, from: f32, started: Instant) -> Self {
        Self {
            open,
            from,
            velocity: 0.0,
            started,
        }
    }

    pub(crate) fn retarget(self, open: bool, now: Instant) -> Self {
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

    pub(crate) fn sample(self, now: Instant) -> Option<f32> {
        self.position(now).map(|(fraction, _)| fraction)
    }

    fn fraction(self, now: Instant) -> f32 {
        self.sample(now).unwrap_or_else(|| self.target())
    }
}

impl Flight {
    fn includes(&self, row: &Row) -> bool {
        row.member().is_some_and(|id| self.members.contains(id))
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
        !self.disclosures.is_empty()
    }

    pub(crate) fn start_disclosure(
        &mut self,
        rows: &[(Row, u64)],
        row_heights: &HashMap<RowKey, f32>,
        header: RowKey,
        open: bool,
        now: Instant,
    ) {
        if let Some(flight) = self.disclosures.get_mut(&header) {
            flight.motion = flight.motion.retarget(open, now);
            flight.landed = false;
            return;
        }
        if self.disclosures.len() >= MAX_FLIGHTS {
            return;
        }
        let Some(index) = rows.iter().position(|(row, _)| row.key() == header) else {
            return;
        };
        let members: HashSet<_> = match &rows[index].0 {
            Row::Work { members, .. } => members.entries().iter().cloned().collect(),
            Row::WorkHeader(_) => HashSet::new(),
            Row::Chain { ids, .. } => ids.iter().cloned().collect(),
            Row::WorkEntry { id, .. } => HashSet::from([id.clone()]),
            Row::Projected { .. }
            | Row::Text { .. }
            | Row::Prompt(_)
            | Row::Compaction(_)
            | Row::Failure(..)
            | Row::Notice(..)
            | Row::Image(_)
            | Row::Unread
            | Row::Status(_)
            | Row::AgentResult(_)
            | Row::AgentStatus(..) => return,
        };
        let heights = row_heights;
        let mut retained = Vec::new();
        let mut captured = HashMap::new();
        let mut seen = HashSet::new();
        for (row, version) in &rows[index + 1..] {
            if !row.member().is_some_and(|id| members.contains(id)) {
                break;
            }
            let Some(height) = heights.get(&row.key()).copied() else {
                continue;
            };
            if captured.len() >= MAX_ROWS {
                break;
            }
            captured.insert(row.key(), height);
            let semantic = row.semantic().clone();
            if seen.insert(semantic.key()) {
                retained.push((semantic, *version));
            }
            if retained.len() >= MAX_ROWS {
                break;
            }
        }
        self.disclosures.insert(
            header,
            Flight {
                members,
                retained,
                keys: Vec::new(),
                heights: captured,
                motion: Expansion::new(open, if open { 0.0 } else { 1.0 }, now),
                landed: false,
            },
        );
    }
    pub(crate) fn retain_disclosure_rows(&mut self, mut rows: Vec<(Row, u64)>) -> Vec<(Row, u64)> {
        for (header, flight) in &mut self.disclosures {
            let Some(index) = rows.iter().position(|(row, _)| row.key() == *header) else {
                continue;
            };
            if flight.motion.open {
                flight.retained = rows[index + 1..]
                    .iter()
                    .take_while(|(row, _)| flight.includes(row))
                    .take(MAX_ROWS)
                    .cloned()
                    .collect();
            } else {
                let present: HashSet<_> = rows.iter().map(|(row, _)| row.key()).collect();
                let retained = flight
                    .retained
                    .iter()
                    .filter(|(row, _)| !present.contains(&row.key()))
                    .cloned();
                rows.splice((index + 1)..=index, retained);
            }
        }
        rows
    }
    pub(crate) fn index_disclosure_rows(&mut self, rows: &[(Row, u64)]) {
        for (header, flight) in &mut self.disclosures {
            let Some(index) = rows.iter().position(|(row, _)| row.key() == *header) else {
                continue;
            };
            flight.keys = rows[index + 1..]
                .iter()
                .take_while(|(row, _)| flight.includes(row))
                .take(MAX_ROWS)
                .map(|(row, _)| row.key())
                .collect();
        }
    }
    pub(crate) fn advance_disclosures(
        &mut self,
        rows: &[(Row, u64)],
        row_heights: &HashMap<RowKey, f32>,
        view: Option<(&ThreadView, &fold::Turns)>,
        now: Instant,
        reduce_motion: bool,
    ) -> DisclosureFrame {
        if self.disclosures.is_empty() && self.disclosure_clips.is_empty() {
            return DisclosureFrame::default();
        }
        let completed: Vec<_> = self
            .disclosures
            .iter()
            .filter(|(_, flight)| reduce_motion || flight.landed)
            .map(|(key, _)| key.clone())
            .collect();
        let refold = !completed.is_empty();
        let mut released = Vec::new();
        for key in completed {
            if let Some(flight) = self.disclosures.remove(&key) {
                released.extend(flight.keys);
                released.extend(flight.heights.into_keys());
            }
        }
        let mut clips: HashMap<RowKey, RowClip> = HashMap::new();
        let mut hidden = HashSet::new();
        let mut fractions = HashMap::new();
        let mut gaps = HashMap::new();
        {
            let heights = row_heights;
            for (header, flight) in &mut self.disclosures {
                if flight.motion.open {
                    for key in &flight.keys {
                        if let Some(height) = heights.get(key) {
                            flight.heights.insert(key.clone(), *height);
                        }
                    }
                }
                let fraction = flight.motion.fraction(now);
                fractions.insert(header.clone(), fraction);
                if let Some((key, gap)) = trailing_gap(view, rows, header, flight, fraction) {
                    gaps.insert(key, gap);
                }
                hidden.extend(flight.members.iter().cloned());
                flight.clip_rows(fraction, &mut clips);
            }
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
        for (header, flight) in &mut self.disclosures {
            let target = if flight.motion.open { 1.0 } else { 0.0 };
            flight.landed = fractions.get(header) == Some(&target)
                && self.disclosure_fractions.get(header) == Some(&target)
                && !flight.keys.iter().any(|key| changed.contains(key))
                && !respaced.iter().any(|key| gaps.contains_key(key));
        }
        self.disclosure_clips = clips;
        self.disclosure_gaps = gaps;
        self.disclosure_hidden = hidden;
        self.disclosure_fractions = fractions;
        released.extend(changed.iter().cloned());
        DisclosureFrame {
            active: !self.disclosures.is_empty(),
            refold,
            changed: changed.into_iter().chain(respaced).collect(),
            released,
        }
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
    header: &RowKey,
    flight: &Flight,
    fraction: f32,
) -> Option<(RowKey, f32)> {
    let (view, turns) = view?;
    let index = rows.iter().position(|(row, _)| row.key() == *header)?;
    let members = rows[index + 1..]
        .iter()
        .take_while(|(row, _)| flight.includes(row))
        .count();
    let after = index + 1 + members;
    let trailing = rows.get(after)?;
    let closed = fold::gap(view, turns, &[rows[index].clone(), trailing.clone()], 1);
    let open = fold::gap(view, turns, &rows[after - 1..=after], 1);
    (closed != open).then(|| (trailing.0.key(), (open - closed).mul_add(fraction, closed)))
}

#[cfg(test)]
#[path = "../../tests/conversation/disclosure.rs"]
mod tests;
