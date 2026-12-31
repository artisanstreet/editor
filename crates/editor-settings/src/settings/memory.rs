use std::collections::{BTreeMap, HashSet};

use artisan_api::{Memory, MemoryScope, MemorySummary, Project, ProjectId, ReviseMemory};
use editor_core::Problem;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MemoryKey {
    pub scope: MemoryScope,
    pub name: String,
}

impl MemoryKey {
    #[must_use]
    pub fn of(summary: &MemorySummary) -> Self {
        Self {
            scope: summary.scope.clone(),
            name: summary.name.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub enum Listing {
    #[default]
    Stale,
    Loading,
    ReloadPending,
    Loaded(Vec<MemorySummary>),
    Failed(Problem),
}

#[derive(Debug)]
pub enum Opened {
    Reading(MemoryKey),
    Editing(Memory),
    Saving(Memory),
}

impl Opened {
    #[must_use]
    pub fn key(&self) -> MemoryKey {
        match self {
            Self::Reading(key) => key.clone(),
            Self::Editing(memory) | Self::Saving(memory) => MemoryKey::of(&memory.summary),
        }
    }
}

#[derive(Debug)]
pub enum Operation {
    List,
    Read(MemoryKey),
    Revise(MemoryKey, ReviseMemory),
    Forget(MemoryKey),
}

#[derive(Debug)]
pub enum MemoryResult {
    Listed(Result<Vec<MemorySummary>, Problem>),
    Read(MemoryKey, Result<Memory, Problem>),
    Revised(MemoryKey, Result<Memory, Problem>),
    Forgot(MemoryKey, Result<(), Problem>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub host: String,
    generation: u64,
    read: u64,
}

#[derive(Debug, Default)]
pub struct MemoryForm {
    host: Option<String>,
    generation: u64,
    read: u64,
    pub listing: Listing,
    pub opened: Option<Opened>,
    pub forgetting: HashSet<MemoryKey>,
    pub error: Option<Problem>,
}

impl MemoryForm {
    #[must_use]
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    pub fn sync_host(&mut self, host: Option<String>) {
        if self.host != host {
            *self = Self {
                host,
                generation: self.generation + 1,
                ..Self::default()
            };
        }
    }

    pub fn invalidate(&mut self) {
        match self.listing {
            Listing::Loading => self.listing = Listing::ReloadPending,
            Listing::Loaded(_) | Listing::Failed(_) => self.listing = Listing::Stale,
            Listing::Stale | Listing::ReloadPending => {}
        }
    }

    fn ticket(&self) -> Option<Ticket> {
        Some(Ticket {
            host: self.host.clone()?,
            generation: self.generation,
            read: self.read,
        })
    }

    #[must_use]
    pub const fn saving(&self) -> bool {
        matches!(self.opened, Some(Opened::Saving(_)))
    }

    pub fn list(&mut self) -> Option<(Ticket, Operation)> {
        let ticket = self.ticket()?;
        match self.listing {
            Listing::Stale => {
                self.listing = Listing::Loading;
                Some((ticket, Operation::List))
            }
            Listing::Loading | Listing::ReloadPending | Listing::Loaded(_) | Listing::Failed(_) => {
                None
            }
        }
    }

    pub fn open(&mut self, key: MemoryKey) -> Option<(Ticket, Operation)> {
        if self.saving() || self.forgetting.contains(&key) {
            return None;
        }
        self.read += 1;
        let ticket = self.ticket()?;
        self.error = None;
        self.opened = Some(Opened::Reading(key.clone()));
        Some((ticket, Operation::Read(key)))
    }

    pub fn cancel(&mut self) {
        if !self.saving() {
            self.opened = None;
        }
    }

    pub fn save(&mut self, description: &str, body: &str) -> Option<(Ticket, Operation)> {
        let ticket = self.ticket()?;
        let memory = match self.opened.take() {
            Some(Opened::Editing(memory)) => memory,
            other => {
                self.opened = other;
                return None;
            }
        };
        let key = MemoryKey::of(&memory.summary);
        self.error = None;
        self.opened = Some(Opened::Saving(memory));
        Some((
            ticket,
            Operation::Revise(
                key,
                ReviseMemory {
                    description: description.to_owned(),
                    body: body.to_owned(),
                },
            ),
        ))
    }

    pub fn forget(&mut self, key: MemoryKey) -> Option<(Ticket, Operation)> {
        let ticket = self.ticket()?;
        let open = self.opened.as_ref().map(Opened::key);
        if open.as_ref() == Some(&key) && self.saving() {
            return None;
        }
        if !self.forgetting.insert(key.clone()) {
            return None;
        }
        if open.as_ref() == Some(&key) {
            self.opened = None;
        }
        self.error = None;
        Some((ticket, Operation::Forget(key)))
    }

    pub fn complete(&mut self, ticket: &Ticket, result: MemoryResult) -> Option<Memory> {
        if self.host.as_ref() != Some(&ticket.host) || self.generation != ticket.generation {
            return None;
        }
        match result {
            MemoryResult::Listed(result) => {
                self.listing = match self.listing {
                    Listing::ReloadPending => Listing::Stale,
                    Listing::Loading => match result {
                        Ok(memories) => Listing::Loaded(memories),
                        Err(problem) => Listing::Failed(problem),
                    },
                    Listing::Loaded(_) | Listing::Failed(_) | Listing::Stale => return None,
                };
                None
            }
            MemoryResult::Read(key, result) => {
                if ticket.read != self.read
                    || !matches!(&self.opened, Some(Opened::Reading(open)) if *open == key)
                {
                    return None;
                }
                match result {
                    Ok(memory) => {
                        self.opened = Some(Opened::Editing(memory.clone()));
                        Some(memory)
                    }
                    Err(problem) => {
                        self.opened = None;
                        self.error = Some(problem);
                        None
                    }
                }
            }
            MemoryResult::Revised(key, result) => {
                let Some(Opened::Saving(memory)) = self.opened.take() else {
                    return None;
                };
                match result {
                    Ok(revised) => {
                        self.changed();
                        self.replace(&key, &revised.summary);
                    }
                    Err(problem) => {
                        self.opened = Some(Opened::Editing(memory));
                        self.error = Some(problem);
                    }
                }
                None
            }
            MemoryResult::Forgot(key, result) => {
                self.forgetting.remove(&key);
                match result {
                    Ok(()) => {
                        self.changed();
                        if let Listing::Loaded(memories) = &mut self.listing {
                            memories.retain(|memory| MemoryKey::of(memory) != key);
                        }
                    }
                    Err(problem) => self.error = Some(problem),
                }
                None
            }
        }
    }

    fn changed(&mut self) {
        if matches!(self.listing, Listing::Loading) {
            self.listing = Listing::ReloadPending;
        }
    }

    fn replace(&mut self, key: &MemoryKey, revised: &MemorySummary) {
        if let Listing::Loaded(memories) = &mut self.listing
            && let Some(listed) = memories
                .iter_mut()
                .find(|memory| MemoryKey::of(memory) == *key)
        {
            *listed = revised.clone();
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Grouped<'a> {
    pub global: Vec<&'a MemorySummary>,
    pub projects: Vec<(String, Vec<&'a MemorySummary>)>,
}

#[must_use]
pub fn groups<'a>(
    memories: &'a [MemorySummary],
    projects: &BTreeMap<ProjectId, Project>,
) -> Grouped<'a> {
    let mut global = Vec::new();
    let mut by_project: BTreeMap<(String, ProjectId), Vec<&MemorySummary>> = BTreeMap::new();
    for memory in memories {
        match &memory.scope {
            MemoryScope::Global => global.push(memory),
            MemoryScope::Project { project } => {
                let title = projects
                    .get(project)
                    .map_or_else(|| project.to_string(), |known| known.name.clone());
                by_project
                    .entry((title, project.clone()))
                    .or_default()
                    .push(memory);
            }
        }
    }
    let by_name = |mut memories: Vec<&'a MemorySummary>| {
        memories.sort_by(|left, right| left.name.cmp(&right.name));
        memories
    };
    Grouped {
        global: by_name(global),
        projects: by_project
            .into_iter()
            .map(|((title, _), memories)| (title, by_name(memories)))
            .collect(),
    }
}
