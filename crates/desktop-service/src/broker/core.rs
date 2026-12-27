use super::settings::Settings;
use crate::ipc::{
    Access, Attachment, BrokerEvent, BrokerRefusal, BrokerReply, BrokerRequest, Endpoint,
    ForgeMessage, HelperRole, Lease, Program, ScreenSession, Seat, SessionScene, Ticket,
    Withdrawal,
};
use std::collections::BTreeMap;

const START_ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LinkId(u64);

impl LinkId {
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self(number)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HelperId(u64);

impl std::fmt::Display for HelperId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug)]
pub enum Input {
    Connected {
        link: LinkId,
    },
    Requested {
        link: LinkId,
        program: Program,
        request: BrokerRequest,
    },
    AccessSaved {
        link: LinkId,
        access: Access,
    },
    Disconnected {
        link: LinkId,
    },
    SeatChanged(Seat),
    HelperReady {
        helper: HelperId,
        endpoint: Endpoint,
        ticket: Ticket,
    },
    HelperGone {
        helper: HelperId,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Order {
    Tell {
        link: LinkId,
        message: ForgeMessage,
    },
    Launch {
        helper: HelperId,
        lease: Lease,
        role: HelperRole,
        session: ScreenSession,
    },
    Update {
        helper: HelperId,
        session: ScreenSession,
    },
    Stop {
        helper: HelperId,
    },
    SendAttention {
        link: LinkId,
        session: ScreenSession,
    },
    Save {
        link: LinkId,
        settings: Settings,
    },
}

#[derive(Debug)]
enum Place {
    Withdrawn,
    Queued {
        session: ScreenSession,
    },
    Starting {
        helper: HelperId,
        session: ScreenSession,
        attempt: u8,
    },
    Serving {
        helper: HelperId,
        session: ScreenSession,
        attempt: u8,
    },
}

impl Place {
    const fn helper(&self) -> Option<HelperId> {
        match self {
            Self::Withdrawn | Self::Queued { .. } => None,
            Self::Starting { helper, .. } | Self::Serving { helper, .. } => Some(*helper),
        }
    }
}

#[derive(Debug)]
struct Held {
    link: LinkId,
    role: HelperRole,
    place: Place,
}

#[derive(Debug)]
pub struct Core {
    settings: Settings,
    seat: Seat,
    links: Vec<LinkId>,
    leases: BTreeMap<Lease, Held>,
    leaving_agent: Option<HelperId>,
    next_lease: Lease,
    next_helper: u64,
}

fn place(settings: &Settings, seat: &Seat, role: HelperRole) -> Result<ScreenSession, Withdrawal> {
    let Seat::Showing(session) = seat else {
        return Err(Withdrawal::SeatChanging);
    };
    if session
        .scene
        .account()
        .is_some_and(|account| *account != settings.owner)
    {
        return Err(Withdrawal::AnotherAccount);
    }
    match (role, &session.scene) {
        (HelperRole::Agent, SessionScene::SignIn | SessionScene::Locked { .. }) => {
            Err(Withdrawal::NoDesktopForAgents)
        }
        (HelperRole::Agent, SessionScene::Active { .. }) | (HelperRole::Screen, _) => {
            Ok(session.clone())
        }
    }
}

const fn event(link: LinkId, event: BrokerEvent) -> Order {
    Order::Tell {
        link,
        message: ForgeMessage::Event(event),
    }
}

const fn reply(link: LinkId, reply: BrokerReply) -> Order {
    Order::Tell {
        link,
        message: ForgeMessage::Reply(reply),
    }
}

impl Core {
    #[must_use]
    pub const fn new(settings: Settings) -> Self {
        Self {
            settings,
            seat: Seat::Changing,
            links: Vec::new(),
            leases: BTreeMap::new(),
            leaving_agent: None,
            next_lease: Lease::FIRST,
            next_helper: 0,
        }
    }

    pub fn accept(&mut self, input: Input) -> Vec<Order> {
        match input {
            Input::Connected { link } => {
                self.links.push(link);
                vec![event(link, BrokerEvent::Access(self.settings.access))]
            }
            Input::Requested {
                link,
                program,
                request,
            } => self.request(link, program, request),
            Input::AccessSaved { link, access } => {
                self.settings.access = access;
                self.links
                    .iter()
                    .map(|known| event(*known, BrokerEvent::Access(access)))
                    .chain([reply(link, BrokerReply::Done)])
                    .collect()
            }
            Input::Disconnected { link } => {
                self.links.retain(|known| *known != link);
                let ended: Vec<Held> = self
                    .leases
                    .extract_if(.., |_, held| held.link == link)
                    .map(|(_, held)| held)
                    .collect();
                ended
                    .iter()
                    .filter_map(|held| self.stop(held.role, &held.place))
                    .collect()
            }
            Input::SeatChanged(seat) => self.move_to(seat),
            Input::HelperReady {
                helper,
                endpoint,
                ticket,
            } => self.ready(helper, endpoint, ticket),
            Input::HelperGone { helper } => self.gone(helper),
        }
    }

    fn stop(&mut self, role: HelperRole, place: &Place) -> Option<Order> {
        let helper = place.helper()?;
        if role == HelperRole::Agent {
            self.leaving_agent = Some(helper);
        }
        Some(Order::Stop { helper })
    }

    fn launch(&mut self, lease: Lease, session: ScreenSession, attempt: u8) -> Option<Order> {
        let leaving = self.leaving_agent.is_some();
        let held = self
            .leases
            .get_mut(&lease)
            .expect("invariant: a helper is launched for a held desktop lease");
        if held.role == HelperRole::Agent && leaving {
            held.place = Place::Queued { session };
            return None;
        }
        let helper = HelperId(self.next_helper);
        self.next_helper = self
            .next_helper
            .checked_add(1)
            .expect("invariant: desktop helpers fit in u64");
        held.place = Place::Starting {
            helper,
            session: session.clone(),
            attempt,
        };
        Some(Order::Launch {
            helper,
            lease,
            role: held.role,
            session,
        })
    }

    fn withdraw(&mut self, lease: Lease, reason: Withdrawal) -> Order {
        let held = self
            .leases
            .get_mut(&lease)
            .expect("invariant: a withdrawn desktop lease is held");
        held.place = Place::Withdrawn;
        event(held.link, BrokerEvent::Withdrawn { lease, reason })
    }

    fn request(&mut self, link: LinkId, program: Program, request: BrokerRequest) -> Vec<Order> {
        match request {
            BrokerRequest::Attach {
                role: HelperRole::Agent,
            } if self
                .leases
                .values()
                .any(|held| held.role == HelperRole::Agent) =>
            {
                vec![reply(
                    link,
                    BrokerReply::Refused(BrokerRefusal::AgentsAttached),
                )]
            }
            BrokerRequest::Attach { role } => {
                let lease = self.next_lease;
                self.next_lease = lease.next();
                self.leases.insert(
                    lease,
                    Held {
                        link,
                        role,
                        place: Place::Withdrawn,
                    },
                );
                let follow = match place(&self.settings, &self.seat, role) {
                    Ok(session) => self.launch(lease, session, 1),
                    Err(reason) => Some(self.withdraw(lease, reason)),
                };
                std::iter::once(reply(link, BrokerReply::Leased(lease)))
                    .chain(follow)
                    .collect()
            }
            BrokerRequest::Detach { lease } => {
                if self.held_by(lease, link).is_none() {
                    return vec![reply(
                        link,
                        BrokerReply::Refused(BrokerRefusal::UnknownLease),
                    )];
                }
                let held = self
                    .leases
                    .remove(&lease)
                    .expect("invariant: the detached desktop lease is held");
                self.stop(held.role, &held.place)
                    .into_iter()
                    .chain([reply(link, BrokerReply::Done)])
                    .collect()
            }
            BrokerRequest::SecureAttention { lease } => {
                let order = match self.held_by(lease, link) {
                    Some(Held {
                        role: HelperRole::Screen,
                        place: Place::Serving { session, .. },
                        ..
                    }) => Order::SendAttention {
                        link,
                        session: session.clone(),
                    },
                    Some(_) => reply(link, BrokerReply::Refused(BrokerRefusal::SecureAttention)),
                    None => reply(link, BrokerReply::Refused(BrokerRefusal::UnknownLease)),
                };
                vec![order]
            }
            BrokerRequest::SetAccess(access) => self.set_access(link, program, access),
        }
    }

    fn held_by(&self, lease: Lease, link: LinkId) -> Option<&Held> {
        self.leases.get(&lease).filter(|held| held.link == link)
    }

    fn set_access(&self, link: LinkId, program: Program, access: Access) -> Vec<Order> {
        if access == Access::Unattended && program != Program::Administrator {
            return vec![reply(
                link,
                BrokerReply::Refused(BrokerRefusal::NeedsAdministrator),
            )];
        }
        vec![Order::Save {
            link,
            settings: Settings {
                access,
                owner: self.settings.owner.clone(),
            },
        }]
    }

    fn move_to(&mut self, seat: Seat) -> Vec<Order> {
        if self.seat == seat {
            return Vec::new();
        }
        self.seat = seat;
        let leases: Vec<Lease> = self.leases.keys().copied().collect();
        let mut orders = Vec::new();
        for lease in leases {
            orders.extend(self.follow(lease));
        }
        orders
    }

    fn follow(&mut self, lease: Lease) -> Vec<Order> {
        let held = self
            .leases
            .get_mut(&lease)
            .expect("invariant: a followed desktop lease is held");
        let (link, role) = (held.link, held.role);
        let target = place(&self.settings, &self.seat, role);
        if let (Ok(next), Place::Queued { session }) = (&target, &mut held.place) {
            *session = next.clone();
            return vec![event(link, BrokerEvent::SessionChanged(next.clone()))];
        }
        if let (
            Ok(next),
            Place::Starting {
                helper,
                session,
                attempt,
            }
            | Place::Serving {
                helper,
                session,
                attempt,
            },
        ) = (&target, &mut held.place)
            && next.id == session.id
        {
            if next.scene != session.scene {
                *attempt = 1;
            }
            *session = next.clone();
            return vec![
                Order::Update {
                    helper: *helper,
                    session: next.clone(),
                },
                event(link, BrokerEvent::SessionChanged(next.clone())),
            ];
        }
        let left = std::mem::replace(&mut held.place, Place::Withdrawn);
        let stop = self.stop(role, &left);
        let follow = match target {
            Ok(session) => {
                let moving = event(
                    link,
                    BrokerEvent::Withdrawn {
                        lease,
                        reason: Withdrawal::SeatChanging,
                    },
                );
                std::iter::once(moving)
                    .chain(self.launch(lease, session, 1))
                    .collect()
            }
            Err(reason) => vec![self.withdraw(lease, reason)],
        };
        stop.into_iter().chain(follow).collect()
    }

    fn lease_of(&self, helper: HelperId) -> Option<Lease> {
        self.leases
            .iter()
            .find(|(_, held)| held.place.helper() == Some(helper))
            .map(|(lease, _)| *lease)
    }

    fn ready(&mut self, helper: HelperId, endpoint: Endpoint, ticket: Ticket) -> Vec<Order> {
        let Some(lease) = self.lease_of(helper) else {
            return vec![Order::Stop { helper }];
        };
        let held = self
            .leases
            .get_mut(&lease)
            .expect("invariant: the helper's desktop lease is held");
        match &held.place {
            Place::Starting {
                session, attempt, ..
            } => {
                let session = session.clone();
                held.place = Place::Serving {
                    helper,
                    session: session.clone(),
                    attempt: *attempt,
                };
                vec![event(
                    held.link,
                    BrokerEvent::Attached(Attachment {
                        lease,
                        endpoint,
                        ticket,
                        session,
                    }),
                )]
            }
            Place::Serving { .. } => vec![Order::Stop { helper }],
            Place::Withdrawn | Place::Queued { .. } => {
                unreachable!("invariant: waiting desktop lease {lease} has no helper {helper}")
            }
        }
    }

    fn start_queued(&mut self) -> Option<Order> {
        let (lease, session) = self.leases.iter().find_map(|(lease, held)| {
            if let Place::Queued { session } = &held.place {
                Some((*lease, session.clone()))
            } else {
                None
            }
        })?;
        self.launch(lease, session, 1)
    }

    fn gone(&mut self, helper: HelperId) -> Vec<Order> {
        if self.leaving_agent == Some(helper) {
            self.leaving_agent = None;
            return self.start_queued().into_iter().collect();
        }
        let Some(lease) = self.lease_of(helper) else {
            return Vec::new();
        };
        let held = self
            .leases
            .get(&lease)
            .expect("invariant: the helper's desktop lease is held");
        let link = held.link;
        match &held.place {
            Place::Starting {
                session, attempt, ..
            }
            | Place::Serving {
                session, attempt, ..
            } if *attempt < START_ATTEMPTS => {
                let (session, attempt) = (session.clone(), *attempt + 1);
                std::iter::once(event(
                    link,
                    BrokerEvent::Withdrawn {
                        lease,
                        reason: Withdrawal::SeatChanging,
                    },
                ))
                .chain(self.launch(lease, session, attempt))
                .collect()
            }
            Place::Starting { .. } | Place::Serving { .. } => {
                vec![self.withdraw(lease, Withdrawal::HelperFailed)]
            }
            Place::Withdrawn | Place::Queued { .. } => {
                unreachable!("invariant: waiting desktop lease {lease} has no helper {helper}")
            }
        }
    }
}
