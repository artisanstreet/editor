use super::ticket::Ticket;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

macro_rules! name {
    ($name:ident) => {
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

name!(Account);
name!(SessionId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Lease(u64);

impl Lease {
    pub(crate) const FIRST: Self = Self(1);

    pub(crate) fn next(self) -> Self {
        Self(
            self.0
                .checked_add(1)
                .expect("invariant: desktop leases fit in u64"),
        )
    }
}

impl std::fmt::Display for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Access {
    Unattended,
    AskSomeone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Program {
    Forge,
    UnrecognizedForge,
    Helper,
    Administrator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelperRole {
    Screen,
    Agent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionScene {
    SignIn,
    Active { account: Account },
    Locked { account: Account },
}

impl SessionScene {
    #[must_use]
    pub const fn account(&self) -> Option<&Account> {
        match self {
            Self::SignIn => None,
            Self::Active { account } | Self::Locked { account } => Some(account),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenSession {
    pub id: SessionId,
    pub scene: SessionScene,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Seat {
    Changing,
    Showing(ScreenSession),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Endpoint {
    Socket(PathBuf),
    Pipe(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub lease: Lease,
    pub endpoint: Endpoint,
    pub ticket: Ticket,
    pub session: ScreenSession,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrokerRequest {
    Attach { role: HelperRole },
    Detach { lease: Lease },
    SecureAttention { lease: Lease },
    SetAccess(Access),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum BrokerRefusal {
    #[error("only the account that set up remote desktop can use it")]
    NotOwner,
    #[error("this Forge is not the one that remote desktop was set up with")]
    UnrecognizedForge,
    #[error("only an administrator at the computer can allow unattended access")]
    NeedsAdministrator,
    #[error("the desktop lease is not held by this connection")]
    UnknownLease,
    #[error("agents already have their helper on this desktop")]
    AgentsAttached,
    #[error("the secure attention sequence could not be sent")]
    SecureAttention,
    #[error("the remote desktop settings could not be saved")]
    Settings,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrokerReply {
    Leased(Lease),
    Done,
    Refused(BrokerRefusal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Withdrawal {
    SeatChanging,
    AnotherAccount,
    NoDesktopForAgents,
    HelperFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrokerEvent {
    Access(Access),
    Attached(Attachment),
    Withdrawn { lease: Lease, reason: Withdrawal },
    SessionChanged(ScreenSession),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForgeMessage {
    Reply(BrokerReply),
    Event(BrokerEvent),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceAccess {
    Own,
    Touches(Endpoint),
    Channel(Endpoint),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelperOrder {
    Serve {
        lease: Lease,
        role: HelperRole,
        session: ScreenSession,
        forge: Account,
        ticket: Ticket,
        devices: DeviceAccess,
    },
    SessionChanged(ScreenSession),
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelperReport {
    Ready { lease: Lease, endpoint: Endpoint },
    Stopped { lease: Lease },
}
