use artisan_api::{AccountId, EngineId, Seat};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "Address", into = "Address")]
pub struct Slot {
    engine: EngineId,
    seat: Seat,
}

#[derive(Serialize, Deserialize)]
struct Address {
    engine: EngineId,
    seat: String,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid account slot for {engine}")]
pub struct InvalidSlot {
    engine: EngineId,
}

impl TryFrom<Address> for Slot {
    type Error = InvalidSlot;

    fn try_from(address: Address) -> Result<Self, InvalidSlot> {
        let Address { engine, seat } = address;
        if seat == "primary" {
            Ok(Self::primary(engine))
        } else {
            Self::pooled(engine, AccountId::new(seat))
        }
    }
}

impl From<Slot> for Address {
    fn from(slot: Slot) -> Self {
        Self {
            engine: slot.engine,
            seat: slot.name().to_owned(),
        }
    }
}

impl Slot {
    #[must_use]
    pub const fn primary(engine: EngineId) -> Self {
        Self {
            engine,
            seat: Seat::Primary,
        }
    }

    pub(super) const fn seated(engine: EngineId, seat: Seat) -> Self {
        Self { engine, seat }
    }

    pub fn pooled(engine: EngineId, account: AccountId) -> Result<Self, InvalidSlot> {
        let id = account.as_str();
        if !engine.pools_accounts()
            || id.len() != 12
            || !id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(InvalidSlot { engine });
        }
        Ok(Self {
            engine,
            seat: Seat::Pooled { account },
        })
    }

    #[must_use]
    pub const fn engine(&self) -> EngineId {
        self.engine
    }

    #[must_use]
    pub(super) const fn seat(&self) -> &Seat {
        &self.seat
    }

    #[must_use]
    pub fn name(&self) -> &str {
        match &self.seat {
            Seat::Primary => "primary",
            Seat::Pooled { account } => account.as_str(),
        }
    }
}
