pub mod board;
pub mod control;
pub mod relay;
mod routing;
pub mod workspace;
pub use routing::{Availability, Catalog, Selection};

use crate::{EngineId, ProjectId, ThreadId, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const ENABLED: &str = "daemon_enabled";
pub const PROFILE: &str = "daemon_profile";
pub const BOARD: &str = "daemon_board";
pub const HOUR: Timestamp = 3_600_000;
pub const DAY: Timestamp = HOUR * 24;
const PREFIX: &str = "daemon-";

impl ProjectId {
    #[must_use]
    pub fn conversation(&self) -> ThreadId {
        ThreadId(format!("{PREFIX}{self}"))
    }

    #[must_use]
    pub fn role(&self) -> Role {
        if self.is_scratch() {
            Role::Personal
        } else {
            Role::Project
        }
    }
}

impl ThreadId {
    #[must_use]
    pub fn is_daemon(&self) -> bool {
        self.as_str().starts_with(PREFIX)
    }
}

impl crate::Thread {
    #[must_use]
    pub fn daemon_role(&self) -> Option<Role> {
        if self.is_daemon() {
            Some(self.project_id.role())
        } else {
            self.is_drone().then_some(Role::Drone)
        }
    }

    #[must_use]
    pub fn is_automatic_repair(&self) -> bool {
        self.is_drone()
            && self
                .spawned_by
                .as_ref()
                .is_some_and(|id| id.announcement() == Some(board::Announcement::Incident))
    }

    #[must_use]
    pub fn delegated_to(&self, chat: &ThreadId) -> bool {
        !self.archived
            && self.spawned_by.is_some()
            && !self.project_id.is_scratch()
            && self.parent_thread_id.as_ref() == Some(&ProjectId::scratch().conversation())
            && self.project_id.conversation() == *chat
    }

    #[must_use]
    pub fn is_drone(&self) -> bool {
        self.spawned_by.is_some()
            && self
                .parent_thread_id
                .as_ref()
                .is_some_and(ThreadId::is_daemon)
    }

    #[must_use]
    pub fn is_daemon(&self) -> bool {
        self.parent_thread_id.is_none()
            && self.id.as_str().strip_prefix(PREFIX) == Some(self.project_id.as_str())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Initiative {
    #[default]
    Passive,
    Proactive,
    Cracked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Avatar {
    #[default]
    Studio,
    Robot,
    Sun,
    Moon,
    Bolt,
    User,
}

macro_rules! choices {
    ($name:ident, $first:ident, $($rest:ident),+) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            #[default]
            $first,
            $($rest),+
        }
        impl $name {
            pub const ALL: &'static [Self] = &[Self::$first, $(Self::$rest),+];
        }
    };
}

choices!(
    Shape, Wisp, Orb, Bloom, Squircle, Pebble, Heart, Kitten, Star, Cloud, Pear, Gem, Drop
);
choices!(
    Finish,
    Glacier,
    Aurora,
    Orchid,
    Sunset,
    Ember,
    Citrus,
    Lagoon,
    Moonstone,
    Obsidian,
    Iridescent,
    Chrome,
    Gold,
    PurpleGold,
    CandyRed,
    BlackTitanium,
    Custom
);
choices!(Eyes, Rune, Button, Joy, Sleepy, Wink, Cyclops);
choices!(Extra, None, Orbit, Crown, Wings, Antenna, Sprout);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub shape: Shape,
    pub finish: Finish,
    pub eyes: Eyes,
    pub extra: Extra,
    pub pearl: Pearl,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Pearl(pub [u8; 3], pub [u8; 3]);

impl Default for Pearl {
    fn default() -> Self {
        Self([148, 250, 239], [102, 96, 246])
    }
}

impl std::fmt::Display for Pearl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hex = |[red, green, blue]: [u8; 3]| format!("#{red:02X}{green:02X}{blue:02X}");
        write!(f, "{} {}", hex(self.0), hex(self.1))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("Enter two six-digit colors, for example #94FAEF #6660F6.")]
pub struct InvalidPearl;

impl std::str::FromStr for Pearl {
    type Err = InvalidPearl;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        fn rgb(input: Option<&str>) -> Result<[u8; 3], InvalidPearl> {
            let input = input.ok_or(InvalidPearl)?;
            let hex = input.strip_prefix('#').unwrap_or(input);
            if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(InvalidPearl);
            }
            let [_, r, g, b] = u32::from_str_radix(hex, 16)
                .expect("invariant: six hexadecimal digits fit in u32")
                .to_be_bytes();
            Ok([r, g, b])
        }
        let mut words = value.split_whitespace();
        let pair = Self(rgb(words.next())?, rgb(words.next())?);
        if words.next().is_some() {
            return Err(InvalidPearl);
        }
        Ok(pair)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Personal,
    Project,
    Drone,
    Stimuli,
    Summary,
    Memory,
}

impl Role {
    pub const ALL: [Self; 6] = [
        Self::Personal,
        Self::Project,
        Self::Drone,
        Self::Stimuli,
        Self::Summary,
        Self::Memory,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Personal => "Personal chat",
            Self::Project => "Project chats",
            Self::Drone => "Drone",
            Self::Stimuli => "Stimuli",
            Self::Summary => "Summary",
            Self::Memory => "Memory",
        }
    }

    #[must_use]
    pub const fn background(self) -> bool {
        self.maintenance() || matches!(self, Self::Drone)
    }

    #[must_use]
    pub const fn maintenance(self) -> bool {
        matches!(self, Self::Stimuli | Self::Memory | Self::Summary)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub engine: EngineId,
    pub model: String,
    #[serde(default)]
    pub reasoning: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Assignment {
    pub preferred: Option<Choice>,
    pub fallbacks: Vec<Choice>,
    pub instructions: String,
    #[serde(
        rename = "daily_limit",
        skip_serializing,
        deserialize_with = "discard_limit"
    )]
    pub legacy_limit: (),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuietHours {
    pub start_utc: u8,
    pub end_utc: u8,
}

impl QuietHours {
    #[must_use]
    pub const fn contains(self, now: Timestamp) -> bool {
        let hour = now.rem_euclid(DAY) / HOUR;
        let start = self.start_utc as Timestamp;
        let end = self.end_utc as Timestamp;
        if start < end {
            hour >= start && hour < end
        } else {
            hour >= start || hour < end
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectHours {
    Off,
    #[serde(untagged)]
    Window(QuietHours),
}

impl ProjectHours {
    #[must_use]
    pub const fn hours(self) -> Option<QuietHours> {
        match self {
            Self::Off => None,
            Self::Window(hours) => Some(hours),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectOptions {
    pub instructions: String,
    pub initiative: Option<Initiative>,
    pub notifications: Option<bool>,
    pub concurrency: Option<u8>,
    pub quiet: Option<ProjectHours>,
    #[serde(
        rename = "daily_limit",
        skip_serializing,
        deserialize_with = "discard_limit"
    )]
    pub legacy_limit: (),
    #[serde(
        rename = "roles",
        skip_serializing,
        deserialize_with = "discard_setting"
    )]
    pub legacy_roles: (),
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub avatar: Avatar,
    pub appearance: Appearance,
    pub personality: String,
    pub initiative: Initiative,
    pub notifications: bool,
    pub paused: bool,
    pub quiet: Option<QuietHours>,
    pub reserve: u8,
    #[serde(
        rename = "background_limit",
        skip_serializing,
        deserialize_with = "discard_limit"
    )]
    pub legacy_limit: (),
    #[serde(
        rename = "metered_limit",
        skip_serializing,
        deserialize_with = "discard_setting"
    )]
    pub legacy_requests: (),
    #[serde(
        rename = "metered_cents",
        skip_serializing,
        deserialize_with = "discard_setting"
    )]
    pub legacy_budget: (),
    pub concurrency: u8,
    pub roles: BTreeMap<Role, Assignment>,
    pub projects: BTreeMap<ProjectId, ProjectOptions>,
}

fn discard_setting<'de, D: serde::Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(input).map(drop)
}

fn discard_limit<'de, D: serde::Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    Option::<u16>::deserialize(input).map(drop)
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "Bev".into(),
            avatar: Avatar::default(),
            appearance: Appearance::default(),
            personality: String::new(),
            initiative: Initiative::Passive,
            notifications: true,
            paused: false,
            quiet: None,
            reserve: 25,
            legacy_limit: (),
            legacy_requests: (),
            legacy_budget: (),
            concurrency: 2,
            roles: BTreeMap::new(),
            projects: BTreeMap::new(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InvalidProfile {
    #[error("decode the assistant profile")]
    Decode(#[source] serde_json::Error),
    #[error("Choose a name with 1 to 40 characters on one line.")]
    Name,
    #[error("Instructions must fit in 8,192 bytes.")]
    Instructions,
    #[error("Choose a reserve of 0 to 100 percent and 1 to 8 parallel tasks.")]
    Limits,
    #[error("Quiet hours must be different hours between 0 and 23.")]
    Hours,
    #[error("Select a model and up to four distinct alternatives for {role:?}.")]
    Choices { role: Role },
    #[error("The assistant profile exceeds 256 KiB.")]
    Size,
}

impl Profile {
    pub fn read(value: Option<&serde_json::Value>) -> Result<Self, InvalidProfile> {
        let Some(value) = value else {
            return Ok(Self::default());
        };
        let profile = Self::deserialize(value).map_err(InvalidProfile::Decode)?;
        profile.validate()?;
        Ok(profile)
    }

    pub fn validate(&self) -> Result<(), InvalidProfile> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > 40
            || self.name.chars().any(char::is_control)
        {
            return Err(InvalidProfile::Name);
        }
        if self.reserve > 100 {
            return Err(InvalidProfile::Limits);
        }
        validate_options(&self.personality, self.concurrency, self.quiet, &self.roles)?;
        for options in self.projects.values() {
            validate_options(
                &options.instructions,
                options.concurrency.unwrap_or(self.concurrency),
                options.quiet.and_then(ProjectHours::hours),
                &BTreeMap::new(),
            )?;
        }
        if serde_json::to_vec(self)
            .expect("invariant: assistant settings use string keys")
            .len()
            > 256 * 1024
        {
            return Err(InvalidProfile::Size);
        }
        Ok(())
    }

    #[must_use]
    pub fn assignment(&self, _project: &ProjectId, role: Role) -> Assignment {
        let sources: &[Role] = match role {
            Role::Personal | Role::Project | Role::Summary => {
                &[Role::Personal, Role::Project, Role::Summary]
            }
            Role::Stimuli | Role::Memory => &[Role::Stimuli, Role::Memory],
            Role::Drone => &[Role::Drone],
        };
        let mut assignment = self.roles.get(&role).cloned().unwrap_or_default();
        if let Some(source) = sources
            .iter()
            .filter_map(|key| self.roles.get(key))
            .find(|value| value.preferred.is_some() || !value.fallbacks.is_empty())
        {
            assignment.preferred.clone_from(&source.preferred);
            assignment.fallbacks.clone_from(&source.fallbacks);
        }
        assignment
    }

    #[must_use]
    pub fn initiative(&self, project: &ProjectId) -> Initiative {
        self.projects
            .get(project)
            .and_then(|options| options.initiative)
            .unwrap_or(self.initiative)
    }

    #[must_use]
    pub fn notifications(&self, project: &ProjectId) -> bool {
        self.projects
            .get(project)
            .and_then(|options| options.notifications)
            .unwrap_or(self.notifications)
    }

    #[must_use]
    pub fn quiet_hours(&self, project: &ProjectId) -> Option<QuietHours> {
        self.projects
            .get(project)
            .and_then(|options| options.quiet)
            .map_or(self.quiet, ProjectHours::hours)
    }

    #[must_use]
    pub fn quiet(&self, project: &ProjectId, now: Timestamp) -> bool {
        self.quiet_hours(project)
            .is_some_and(|hours| hours.contains(now))
    }

    #[must_use]
    pub fn concurrency(&self, project: &ProjectId) -> usize {
        self.projects
            .get(project)
            .and_then(|options| options.concurrency)
            .unwrap_or(self.concurrency)
            .into()
    }
}

fn validate_options(
    text: &str,
    concurrency: u8,
    quiet: Option<QuietHours>,
    roles: &BTreeMap<Role, Assignment>,
) -> Result<(), InvalidProfile> {
    if !(1..=8).contains(&concurrency) {
        return Err(InvalidProfile::Limits);
    }
    if quiet.is_some_and(|hours| {
        hours.start_utc >= 24 || hours.end_utc >= 24 || hours.start_utc == hours.end_utc
    }) {
        return Err(InvalidProfile::Hours);
    }
    if text.len() > 8192 || roles.values().any(|role| role.instructions.len() > 8192) {
        return Err(InvalidProfile::Instructions);
    }
    for (&role, assignment) in roles {
        let mut seen = std::collections::BTreeSet::new();
        if assignment.fallbacks.len() > 4
            || assignment
                .preferred
                .iter()
                .chain(&assignment.fallbacks)
                .any(|choice| {
                    choice.model.trim().is_empty()
                        || choice.model.len() > 512
                        || choice.model.chars().any(char::is_control)
                        || choice.reasoning.as_ref().is_some_and(|effort| {
                            effort.len() > 128 || effort.chars().any(char::is_control)
                        })
                        || !seen.insert((choice.engine, &choice.model))
                })
        {
            return Err(InvalidProfile::Choices { role });
        }
    }
    Ok(())
}
