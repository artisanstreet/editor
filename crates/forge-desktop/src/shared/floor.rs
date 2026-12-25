use super::held::{Action, Held, Step};
use artisan_api::{
    ThreadId,
    desktop::shared::{
        ControlCommand, ControlFailure, Displays, Event, Holder, InputFailure, Obstacle,
        Participant, ParticipantId, Role, Roster, Stage,
    },
};
use std::{collections::BTreeMap, time::Duration};
use tokio::{sync::watch, time::Instant};

const QUIET: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub enum Entrant {
    Person { name: String },
    Agent { name: String, thread: ThreadId },
}

#[derive(Debug)]
struct Grip {
    holder: ParticipantId,
    held: Held,
    used: Instant,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub(super) actions: Vec<Action>,
    pub(super) secure_attention: bool,
}

#[derive(Debug)]
pub struct Floor {
    stage: Stage,
    people: BTreeMap<ParticipantId, Participant>,
    grip: Option<Grip>,
    asking: Vec<ParticipantId>,
    touched: Option<Instant>,
    next: u64,
    holder: watch::Sender<Option<ParticipantId>>,
}

impl Default for Floor {
    fn default() -> Self {
        Self {
            stage: Stage::Starting,
            people: BTreeMap::new(),
            grip: None,
            asking: Vec::new(),
            touched: None,
            next: 1,
            holder: watch::Sender::default(),
        }
    }
}

impl Floor {
    #[must_use]
    pub const fn stage(&self) -> Stage {
        self.stage
    }

    pub fn join(&mut self, entrant: Entrant) -> ParticipantId {
        let id = ParticipantId::new(self.next);
        self.next = self
            .next
            .checked_add(1)
            .expect("invariant: desktop participants fit in u64");
        let (name, role) = match entrant {
            Entrant::Person { name } => (name, Role::Person),
            Entrant::Agent { name, thread } => (name, Role::Agent { thread }),
        };
        self.people.insert(id, Participant { id, name, role });
        id
    }

    fn is_agent(&self, id: ParticipantId) -> bool {
        self.people
            .get(&id)
            .is_some_and(|participant| matches!(participant.role, Role::Agent { .. }))
    }

    fn holds(&self, id: ParticipantId) -> bool {
        self.grip.as_ref().is_some_and(|grip| grip.holder == id)
    }

    #[must_use]
    pub fn holder(&self) -> watch::Receiver<Option<ParticipantId>> {
        self.holder.subscribe()
    }

    fn drop_grip(&mut self) -> Vec<Action> {
        self.holder.send_replace(None);
        self.grip
            .take()
            .map_or_else(Vec::new, |mut grip| grip.held.release())
    }

    fn pass(&mut self, to: ParticipantId, now: Instant) -> Vec<Action> {
        let released = self.drop_grip();
        self.asking.retain(|asking| *asking != to);
        self.grip = Some(Grip {
            holder: to,
            held: Held::default(),
            used: now,
        });
        self.holder.send_replace(Some(to));
        released
    }

    fn queue(&mut self, id: ParticipantId) {
        if !self.asking.contains(&id) {
            self.asking.push(id);
        }
    }

    pub fn leave(&mut self, id: ParticipantId) -> Vec<Action> {
        self.people.remove(&id);
        self.asking.retain(|asking| *asking != id);
        if self.holds(id) {
            self.drop_grip()
        } else {
            Vec::new()
        }
    }

    pub fn let_go(&mut self, id: ParticipantId) -> Vec<Action> {
        match &mut self.grip {
            Some(grip) if grip.holder == id => grip.held.release(),
            Some(_) | None => Vec::new(),
        }
    }

    fn locally_used(&self, now: Instant) -> bool {
        self.touched
            .is_some_and(|touched| now.saturating_duration_since(touched) < QUIET)
    }

    fn free_for_agents(&self, now: Instant) -> bool {
        self.stage.open_to_agents()
            && !self.locally_used(now)
            && self.grip.as_ref().is_none_or(|grip| {
                !self.is_agent(grip.holder)
                    && grip.held.is_empty()
                    && now.saturating_duration_since(grip.used) >= QUIET
            })
    }

    pub fn control(
        &mut self,
        id: ParticipantId,
        command: ControlCommand,
        now: Instant,
    ) -> Result<Vec<Action>, ControlFailure> {
        match command {
            ControlCommand::Release => {
                self.asking.retain(|asking| *asking != id);
                if self.holds(id) {
                    Ok(self.drop_grip())
                } else {
                    Ok(Vec::new())
                }
            }
            ControlCommand::Give { to } => {
                if !self.holds(id) {
                    return Err(ControlFailure::NotHolding);
                }
                if !self.people.contains_key(&to) {
                    return Err(ControlFailure::Gone);
                }
                if self.is_agent(to) && !self.stage.open_to_agents() {
                    return Err(ControlFailure::PeopleOnly);
                }
                Ok(self.pass(to, now))
            }
            ControlCommand::Decline { asking } => {
                if !self.holds(id) {
                    return Err(ControlFailure::NotHolding);
                }
                self.asking.retain(|waiting| *waiting != asking);
                Ok(Vec::new())
            }
            ControlCommand::Request | ControlCommand::Take if self.holds(id) => Ok(Vec::new()),
            ControlCommand::Request | ControlCommand::Take if self.is_agent(id) => {
                if command == ControlCommand::Take {
                    return Err(ControlFailure::AgentCannotTake);
                }
                if !self.stage.open_to_agents() {
                    return Err(if self.stage.controllable() {
                        ControlFailure::PeopleOnly
                    } else {
                        ControlFailure::NotControllable
                    });
                }
                self.queue(id);
                Ok(self.settle(now))
            }
            ControlCommand::Request | ControlCommand::Take => {
                if !self.stage.controllable() {
                    return Err(ControlFailure::NotControllable);
                }
                let person_holds = self
                    .grip
                    .as_ref()
                    .is_some_and(|grip| !self.is_agent(grip.holder));
                if command == ControlCommand::Request && person_holds {
                    self.queue(id);
                    return Ok(Vec::new());
                }
                Ok(self.pass(id, now))
            }
        }
    }

    pub fn reach(&mut self, id: ParticipantId, now: Instant) -> Option<Vec<Action>> {
        if self.holds(id) {
            return Some(Vec::new());
        }
        let displaced = self.grip.as_ref().map(|grip| grip.holder);
        if self.is_agent(id) || displaced.is_some_and(|holder| !self.is_agent(holder)) {
            return None;
        }
        let released = self.pass(id, now);
        if let Some(agent) = displaced {
            self.queue(agent);
        }
        Some(released)
    }

    pub fn input(
        &mut self,
        id: ParticipantId,
        events: Vec<Event>,
        displays: &Displays,
        now: Instant,
    ) -> Result<Outcome, InputFailure> {
        let mut outcome = Outcome::default();
        if events.is_empty() {
            return Ok(outcome);
        }
        if let Some(obstacle) = self.blocked() {
            return Err(InputFailure::Blocked(obstacle));
        }
        if !self.holds(id) && events.iter().all(|event| *event == Event::ReleaseAll) {
            return Ok(outcome);
        }
        outcome.actions = self.reach(id, now).ok_or(InputFailure::NotHolding)?;
        if self.is_agent(id) && (self.locally_used(now) || !self.stage.open_to_agents()) {
            return Err(InputFailure::NotHolding);
        }
        if self.is_agent(id) && events.contains(&Event::SecureAttention) {
            return Err(InputFailure::Unsupported);
        }
        let grip = self
            .grip
            .as_mut()
            .expect("invariant: the participant sending desktop input holds control");
        grip.used = now;
        for event in events {
            let Some(event) = place(event, displays) else {
                continue;
            };
            for step in grip.held.follow(event) {
                match step {
                    Step::Act(action) => outcome.actions.push(action),
                    Step::SecureAttention => outcome.secure_attention = true,
                }
            }
        }
        Ok(outcome)
    }

    const fn blocked(&self) -> Option<Obstacle> {
        use artisan_api::desktop::shared::Control;
        match self.stage {
            Stage::Showing {
                control: Control::Possible,
                ..
            } => None,
            Stage::Showing {
                control: Control::Blocked(obstacle),
                ..
            }
            | Stage::Hidden { obstacle, .. } => Some(obstacle),
            Stage::Starting | Stage::NoDisplay => Some(Obstacle::DisplayAsleep),
        }
    }

    pub fn show(&mut self, stage: Stage) -> Vec<Action> {
        if self.stage == stage {
            return Vec::new();
        }
        self.stage = stage;
        let agent = self
            .grip
            .as_ref()
            .map(|grip| grip.holder)
            .filter(|holder| self.is_agent(*holder));
        if let Some(agent) = agent {
            if stage.open_to_agents() {
                return Vec::new();
            }
            self.queue(agent);
            return self.drop_grip();
        }
        self.grip
            .as_mut()
            .map_or_else(Vec::new, |grip| grip.held.release())
    }

    pub fn touch(&mut self, at: Instant) -> Vec<Action> {
        if self.touched.is_some_and(|last| at <= last) {
            return Vec::new();
        }
        self.touched = Some(at);
        let agent = self
            .grip
            .as_ref()
            .map(|grip| grip.holder)
            .filter(|holder| self.is_agent(*holder));
        agent.map_or_else(Vec::new, |agent| {
            self.queue(agent);
            self.drop_grip()
        })
    }

    pub fn settle(&mut self, now: Instant) -> Vec<Action> {
        if !self.free_for_agents(now) {
            return Vec::new();
        }
        let waiting = self.asking.iter().copied().find(|id| self.is_agent(*id));
        waiting.map_or_else(Vec::new, |agent| self.pass(agent, now))
    }

    #[must_use]
    pub fn roster(&self, you: ParticipantId, now: Instant) -> Roster {
        let holder = match &self.grip {
            Some(grip) => Holder::Participant(grip.holder),
            None if self.locally_used(now) => Holder::SomeoneAtTheComputer,
            None => Holder::Nobody,
        };
        Roster {
            you,
            participants: self.people.values().cloned().collect(),
            holder,
            asking: self.asking.clone(),
        }
    }
}

fn place(event: Event, displays: &Displays) -> Option<Event> {
    let fit = |at: artisan_api::desktop::shared::At| {
        displays
            .find(at.display)
            .map(|display| at.within(display.pixels))
    };
    Some(match event {
        Event::Move { at } => Event::Move { at: fit(at)? },
        Event::Button {
            at,
            button,
            change,
            modifiers,
        } => Event::Button {
            at: fit(at)?,
            button,
            change,
            modifiers,
        },
        Event::Wheel { at, by, modifiers } => Event::Wheel {
            at: fit(at)?,
            by,
            modifiers,
        },
        Event::Touch { contact, at, phase } => Event::Touch {
            contact,
            at: fit(at)?,
            phase,
        },
        Event::Pen { at, phase, pen } => Event::Pen {
            at: fit(at)?,
            phase,
            pen,
        },
        event @ (Event::Key { .. }
        | Event::Text(_)
        | Event::MoveBy { .. }
        | Event::SecureAttention
        | Event::ReleaseAll) => event,
    })
}

#[cfg(test)]
#[path = "../../tests/shared/floor.rs"]
mod tests;
