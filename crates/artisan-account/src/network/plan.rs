use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extension {
    Adr,
    Unrecognized(String),
}

impl From<String> for Extension {
    fn from(name: String) -> Self {
        match name.as_str() {
            "adr" => Self::Adr,
            _ => Self::Unrecognized(name),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subscription {
    Free,
    Plus { extensions: Vec<Extension> },
    Infinite,
    Staff,
}

impl Subscription {
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Plus { .. } => "Plus",
            Self::Infinite => "Infinite",
            Self::Staff => "Staff",
        }
    }

    #[must_use]
    pub fn includes_remote_desktop(&self) -> bool {
        match self {
            Self::Free => false,
            Self::Plus { extensions } => extensions.contains(&Extension::Adr),
            Self::Infinite | Self::Staff => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Allowance {
    Limited { bytes: u64 },
    Unlimited,
}

impl Allowance {
    #[must_use]
    pub fn used_percent(self, used: u64) -> Option<u8> {
        match self {
            Self::Limited { bytes } => Some(used.saturating_mul(100).checked_div(bytes).map_or(
                100,
                |percent| {
                    u8::try_from(percent.min(100)).expect("invariant: a percentage is at most 100")
                },
            )),
            Self::Unlimited => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "QuotaReply")]
pub struct RelayQuota {
    pub subscription: Subscription,
    pub allowance: Allowance,
    pub period: String,
    pub bytes_used: u64,
}

#[derive(Debug, thiserror::Error)]
enum InvalidQuota {
    #[error("Core sent no subscription for its plan {plan:?} in {period}")]
    Plan {
        plan: Option<String>,
        period: String,
    },
    #[error("Core sent neither an allowance nor a byte limit for {period}")]
    Allowance { period: String },
}

#[derive(Deserialize)]
struct QuotaReply {
    plan: Option<String>,
    subscription: Option<SubscriptionReply>,
    allowance: Option<Allowance>,
    period: String,
    bytes_used: u64,
    bytes_limit: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum SubscriptionReply {
    Free,
    Plus { extensions: Vec<String> },
    Infinite,
    Staff,
}

impl From<SubscriptionReply> for Subscription {
    fn from(reply: SubscriptionReply) -> Self {
        match reply {
            SubscriptionReply::Free => Self::Free,
            SubscriptionReply::Plus { extensions } => Self::Plus {
                extensions: extensions.into_iter().map(Extension::from).collect(),
            },
            SubscriptionReply::Infinite => Self::Infinite,
            SubscriptionReply::Staff => Self::Staff,
        }
    }
}

fn retired_plan(plan: &str) -> Option<Subscription> {
    match plan {
        "free" => Some(Subscription::Free),
        "go" | "pro" | "ultra" => Some(Subscription::Infinite),
        _ => None,
    }
}

impl TryFrom<QuotaReply> for RelayQuota {
    type Error = InvalidQuota;

    fn try_from(reply: QuotaReply) -> Result<Self, InvalidQuota> {
        let QuotaReply {
            plan,
            subscription,
            allowance,
            period,
            bytes_used,
            bytes_limit,
        } = reply;
        let Some(subscription) = subscription
            .map(Subscription::from)
            .or_else(|| plan.as_deref().and_then(retired_plan))
        else {
            return Err(InvalidQuota::Plan { plan, period });
        };
        let Some(allowance) =
            allowance.or_else(|| bytes_limit.map(|bytes| Allowance::Limited { bytes }))
        else {
            return Err(InvalidQuota::Allowance { period });
        };
        Ok(Self {
            subscription,
            allowance,
            period,
            bytes_used,
        })
    }
}
