use super::{Availability, Choice, DAY, Profile, Role, Selection};
use crate::{EngineId, ItemId, ProjectId, RunId, Seq, ThreadId, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

const REMINDER: &str = "reminder-";
const INCIDENT: &str = "incident-";
const FAILED_TEST: &str = "incident-test-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Announcement {
    Reminder,
    Incident,
}

impl ItemId {
    #[must_use]
    pub fn reminder(&self) -> Self {
        Self(format!("{REMINDER}{self}"))
    }

    #[must_use]
    pub fn incident() -> Self {
        Self(format!("{INCIDENT}{}", Self::new()))
    }

    #[must_use]
    pub fn test_incident(&self) -> Self {
        Self(format!("{FAILED_TEST}{self}"))
    }

    #[must_use]
    pub fn failed_test(&self) -> Option<Self> {
        self.as_str().strip_prefix(FAILED_TEST).map(Self::from)
    }

    #[must_use]
    pub fn announcement(&self) -> Option<Announcement> {
        if self.as_str().starts_with(REMINDER) {
            Some(Announcement::Reminder)
        } else if self.as_str().starts_with(INCIDENT) {
            Some(Announcement::Incident)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Board {
    pub activation: Seq,
    pub cursor: Seq,
    pub reset: Seq,
    pub project_reset: BTreeMap<ProjectId, Seq>,
    pub answered_through: BTreeMap<ProjectId, Seq>,
    pub last_message: BTreeMap<ProjectId, Timestamp>,
    pub recent: BTreeMap<ProjectId, Entry>,
    pub briefing: Option<Briefing>,
    pub summary_due: Option<Timestamp>,
    pub memory_due: BTreeMap<ProjectId, Timestamp>,
    pub poll_due: BTreeMap<ProjectId, Timestamp>,
    pub requested: bool,
    pub watches: BTreeMap<ItemId, Watch>,
    pub pending: VecDeque<Incident>,
    pub seen: BTreeMap<String, Timestamp>,
    pub cooling: Vec<Cooldown>,
    pub resting: Vec<Allowance>,
    pub ledger: Ledger,
    pub activity: VecDeque<Activity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub thread: ThreadId,
    pub item: ItemId,
    pub seq: Seq,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub project: ProjectId,
    pub at: Timestamp,
    pub source: Source,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Briefing {
    pub through: Seq,
    pub written: Timestamp,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub project: ProjectId,
    pub purpose: String,
    pub condition: Condition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Condition {
    Reminder { at: Timestamp },
    Tests,
    Checks,
    Reviews,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incident {
    pub id: ItemId,
    pub project: ProjectId,
    pub due: Timestamp,
    pub trigger: Trigger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Trigger {
    Test {
        source: Source,
        command: String,
        suite: [u8; 32],
        revision: Option<String>,
    },
    Check {
        revision: String,
        name: String,
        url: String,
    },
    Review {
        review: String,
        revision: String,
        title: String,
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowance {
    pub engine: EngineId,
    pub seat: crate::Seat,
    #[serde(default)]
    provider: Option<String>,
    pub until: Timestamp,
}

impl Allowance {
    pub(super) fn provider(engine: EngineId, model: &str) -> Option<&str> {
        match engine {
            EngineId::OpenCode => model.split_once('/').map(|(provider, _)| provider),
            EngineId::Claude | EngineId::Codex | EngineId::Antigravity => None,
        }
    }

    pub(super) fn includes(&self, choice: &Choice, seat: &crate::Seat) -> bool {
        self.engine == choice.engine
            && self.seat == *seat
            && self.provider.as_deref().is_none_or(|provider| {
                Self::provider(choice.engine, &choice.model) == Some(provider)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cooldown {
    pub choice: Choice,
    pub until: Timestamp,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    pub day: i64,
    pub background: u32,
    pub metered: u32,
    #[serde(default)]
    pub spent: Usd,
    #[serde(default)]
    pub receipt: Receipt,
    pub roles: BTreeMap<Role, u32>,
    pub usage: BTreeMap<Role, Tokens>,
    pub projects: BTreeMap<ProjectId, u32>,
    #[serde(default)]
    per_project: BTreeMap<ProjectId, BTreeMap<Role, RoleUsage>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleUsage {
    pub requests: u32,
    pub tokens: Tokens,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub at: Timestamp,
    pub project: ProjectId,
    pub role: Role,
    pub detail: Detail,
    pub thread: Option<ThreadId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Detail {
    Note(String),
    Run {
        engine: EngineId,
        model: Option<String>,
        outcome: crate::RunOutcome,
        usage: Tokens,
    },
}

impl Tokens {
    fn add(&mut self, usage: Self) {
        self.input = self.input.saturating_add(usage.input);
        self.cached = self.cached.saturating_add(usage.cached);
        self.output = self.output.saturating_add(usage.output);
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Receipt {
    #[default]
    Ready,
    Pending {
        run: RunId,
    },
    Unreported,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Usd(u64);

impl Usd {
    #[must_use]
    pub const fn cents(cents: u32) -> Self {
        Self(cents as u64 * 10_000)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a finite nonnegative charge rounds up to microdollars and saturates on overflow"
    )]
    #[must_use]
    pub fn reported(dollars: f64) -> Option<Self> {
        (dollars.is_finite() && dollars >= 0.0).then(|| Self((dollars * 1_000_000.0).ceil() as u64))
    }
}

impl std::fmt::Display for Usd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let fraction = format!("{:06}", self.0 % 1_000_000);
        let digits = fraction.trim_end_matches('0').len().max(2);
        write!(f, "{}.{fraction:.digits$}", self.0 / 1_000_000)
    }
}

impl Ledger {
    #[must_use]
    pub fn permits_metered(&self, profile: &Profile, now: Timestamp) -> bool {
        profile.metered_limit > 0
            && profile.metered_cents > 0
            && (self.day != now.div_euclid(DAY)
                || (self.metered < u32::from(profile.metered_limit)
                    && self.spent.0 < Usd::cents(profile.metered_cents).0
                    && self.receipt == Receipt::Ready))
    }

    pub fn settle_charge(&mut self, id: &RunId, charge: Option<Usd>) {
        if matches!(&self.receipt, Receipt::Pending { run } if run == id) {
            self.receipt = match charge {
                Some(cost) => {
                    self.spent.0 = self.spent.0.saturating_add(cost.0);
                    Receipt::Ready
                }
                None => Receipt::Unreported,
            };
        }
    }

    #[must_use]
    pub fn totals(&self, project: Option<&ProjectId>, role: Role) -> RoleUsage {
        match project {
            Some(project) => self
                .per_project
                .get(project)
                .and_then(|roles| roles.get(&role))
                .copied()
                .unwrap_or_default(),
            None => RoleUsage {
                requests: self.roles.get(&role).copied().unwrap_or(0),
                tokens: self.usage.get(&role).copied().unwrap_or_default(),
            },
        }
    }

    fn for_role(&mut self, project: &ProjectId, role: Role) -> &mut RoleUsage {
        self.per_project
            .entry(project.clone())
            .or_default()
            .entry(role)
            .or_default()
    }

    pub fn record_usage(
        &mut self,
        project: &ProjectId,
        role: Role,
        started_at: Timestamp,
        usage: Tokens,
    ) {
        if self.day == started_at.div_euclid(DAY) && usage != Tokens::default() {
            self.usage.entry(role).or_default().add(usage);
            self.for_role(project, role).tokens.add(usage);
        }
    }
}

impl Board {
    #[must_use]
    pub fn reset_after(&self, project: &ProjectId) -> Seq {
        self.project_reset
            .get(project)
            .copied()
            .unwrap_or(0)
            .max(self.reset)
    }

    pub fn invalidate(&mut self, project: Option<&ProjectId>, through: Seq) {
        let keep = |id: &ProjectId| project.is_some_and(|project| project != id);
        if let Some(project) = project {
            self.project_reset.insert(project.clone(), through);
        } else {
            self.reset = through;
            self.project_reset.clear();
        }
        self.memory_due.retain(|id, _| keep(id));
        self.recent.retain(|id, _| keep(id));
        if let Some(briefing) = &mut self.briefing {
            briefing.entries.retain(|entry| keep(&entry.project));
        }
        if self.recent.is_empty() {
            self.summary_due = None;
        }
    }

    pub fn observe_message(&mut self, project: &ProjectId, at: Timestamp) {
        self.last_message
            .entry(project.clone())
            .and_modify(|last| *last = (*last).max(at))
            .or_insert(at);
    }

    pub fn answered(&mut self, project: ProjectId, seq: Seq) {
        if project.is_scratch() {
            return;
        }
        if self
            .recent
            .get(&project)
            .is_some_and(|entry| entry.source.seq < seq)
        {
            self.recent.remove(&project);
            if let Some(briefing) = &mut self.briefing {
                briefing.entries.retain(|entry| entry.project != project);
            }
            if self.recent.keys().all(ProjectId::is_scratch) {
                self.summary_due = None;
                self.requested = false;
            }
        }
        self.answered_through.insert(project, seq);
    }

    pub fn record(&mut self, event: Activity) {
        self.activity.push_front(event);
        self.activity.truncate(64);
    }

    pub fn update(&mut self, entry: Entry, now: Timestamp) {
        let project = entry.project.clone();
        if entry.source.seq <= self.reset_after(&project)
            || self
                .answered_through
                .get(&project)
                .is_some_and(|&seq| entry.source.seq <= seq)
            || self
                .recent
                .get(&project)
                .is_some_and(|old| old.source.seq >= entry.source.seq)
        {
            return;
        }
        self.answered_through.remove(&project);
        self.observe_message(&project, entry.at);
        self.recent.insert(project.clone(), entry);
        let due = now.saturating_add(300_000);
        if !project.is_scratch() {
            self.summary_due.get_or_insert(due);
        }
        self.memory_due.entry(project).or_insert(due);
    }

    #[must_use]
    pub fn home(&self) -> Vec<&Entry> {
        let through = self.briefing.as_ref().map_or(0, |brief| brief.through);
        let mut entries = self
            .recent
            .values()
            .filter(|item| !item.project.is_scratch() && item.source.seq > through)
            .collect::<Vec<_>>();
        entries.sort_by_key(|item| std::cmp::Reverse(item.at));
        if let Some(brief) = &self.briefing {
            entries.extend(brief.entries.iter().filter(|entry| {
                self.recent
                    .get(&entry.project)
                    .is_some_and(|current| current.source == entry.source)
            }));
        }
        entries
    }

    pub fn retain_projects(&mut self, keep: impl Fn(&ProjectId) -> bool) {
        self.recent.retain(|project, _| keep(project));
        self.answered_through.retain(|project, _| keep(project));
        self.last_message.retain(|project, _| keep(project));
        self.poll_due.retain(|project, _| keep(project));
        self.memory_due.retain(|project, _| keep(project));
        self.pending.retain(|incident| keep(&incident.project));
        self.watches.retain(|_, watch| keep(&watch.project));
        self.activity.retain(|event| keep(&event.project));
        if let Some(briefing) = self.briefing.as_mut() {
            briefing.entries.retain(|entry| keep(&entry.project));
        }
    }

    pub fn remove_watch(&mut self, id: &ItemId) -> Option<Watch> {
        let removed = self.watches.remove(id)?;
        let project = &removed.project;
        if !self.watches.values().any(|watch| {
            &watch.project == project
                && matches!(watch.condition, Condition::Checks | Condition::Reviews)
        }) {
            self.poll_due.remove(project);
        }
        Some(removed)
    }

    pub fn reserve(
        &mut self,
        profile: &Profile,
        project: &ProjectId,
        role: Role,
        now: Timestamp,
        run: &RunId,
        selection: &Selection,
    ) -> Result<(), Availability> {
        if role.maintenance() && profile.paused {
            return Err(Availability::Paused);
        }
        let day = now.div_euclid(DAY);
        if self.ledger.day != day {
            self.ledger = Ledger {
                day,
                ..Ledger::default()
            };
        }
        let ledger = &mut self.ledger;
        let role_limit = profile
            .roles
            .get(&role)
            .and_then(|assignment| assignment.daily_limit);
        let options = profile.projects.get(project);
        let scoped = options
            .and_then(|options| options.roles.get(&role))
            .and_then(|assignment| assignment.daily_limit);
        let project_limit = options.and_then(|rules| rules.daily_limit);
        let background = role.background();
        if selection.metered && !ledger.permits_metered(profile, now) {
            return Err(Availability::Metered);
        }
        if role_limit
            .is_some_and(|limit| ledger.roles.get(&role).copied().unwrap_or(0) >= u32::from(limit))
            || scoped.is_some_and(|limit| {
                ledger.totals(Some(project), role).requests >= u32::from(limit)
            })
            || background
                && (ledger.background >= u32::from(profile.background_limit)
                    || project_limit.is_some_and(|limit| {
                        ledger.projects.get(project).copied().unwrap_or(0) >= u32::from(limit)
                    }))
        {
            return Err(Availability::DailyLimit);
        }
        *ledger.roles.entry(role).or_default() += 1;
        ledger.for_role(project, role).requests += 1;
        if selection.metered {
            ledger.metered += 1;
            ledger.receipt = Receipt::Pending { run: run.clone() };
        }
        if background {
            ledger.background += 1;
            *ledger.projects.entry(project.clone()).or_default() += 1;
        }
        Ok(())
    }

    pub fn rest(
        &mut self,
        engine: EngineId,
        model: &str,
        seat: crate::Seat,
        now: Timestamp,
        until: Timestamp,
    ) {
        let provider = Allowance::provider(engine, model).map(str::to_owned);
        self.resting.retain(|entry| {
            (entry.engine != engine || entry.seat != seat || entry.provider != provider)
                && entry.until > now
        });
        self.resting.push(Allowance {
            engine,
            seat,
            provider,
            until,
        });
    }

    pub fn cool(&mut self, engine: EngineId, model: String, now: Timestamp, until: Timestamp) {
        let choice = Choice {
            engine,
            model,
            reasoning: None,
        };
        self.cooling
            .retain(|entry| !entry.choice.same_model(&choice) && entry.until > now);
        self.cooling.push(Cooldown { choice, until });
    }
}
