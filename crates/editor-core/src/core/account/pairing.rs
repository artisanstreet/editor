use super::{Account, Message};
use crate::core::Problem;
use crate::core::runtime::{AbortOnDropHandle, runtime};
use artisan_account::network::{CoreSessionClient, NetworkError, SessionToken};
use std::collections::BTreeSet;
use std::time::Duration;

const APPROVAL_POLL: Duration = Duration::from_secs(2);
const APPROVAL_POLLS: u32 = 150;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ComputerPairing {
    #[default]
    Closed,
    Entering,
    Claiming,
    AwaitingApproval,
    Failed(Problem),
}

#[derive(Default)]
pub(super) struct Pairing {
    shown: ComputerPairing,
    pub(super) generation: u64,
    task: Option<AbortOnDropHandle<()>>,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum PairComputerError {
    #[error("claim the computer's pairing code")]
    Claim(#[source] NetworkError),
    #[error("the computer did not join the account after {polls} checks")]
    Unapproved { polls: u32 },
}

impl PairComputerError {
    const fn headline(&self) -> &'static str {
        match self {
            Self::Claim(error) if error.is_unreachable() => "Couldn't reach your account.",
            Self::Claim(_) => "That code didn't work. It may be mistyped or expired.",
            Self::Unapproved { .. } => "The other computer hasn't approved this account.",
        }
    }
}

pub(super) enum PairingStep {
    Claimed,
    Joined,
    Failed(PairComputerError),
}

async fn joined(
    http: &CoreSessionClient,
    session: &SessionToken,
    known: &BTreeSet<String>,
) -> PairingStep {
    for _ in 0..APPROVAL_POLLS {
        match http.me(session).await {
            Ok(profile) => {
                if crate::core::access::live_machines(&profile)
                    .any(|machine| !known.contains(&machine.id))
                {
                    return PairingStep::Joined;
                }
            }
            Err(error) => {
                tracing::warn!(
                    error = %::diagnostics::chain(&error),
                    "couldn't check whether the new computer joined"
                );
            }
        }
        artisan_runtime::sleep(APPROVAL_POLL)
            .await
            .expect("invariant: Editor timers remain available");
    }
    PairingStep::Failed(PairComputerError::Unapproved {
        polls: APPROVAL_POLLS,
    })
}

impl Account {
    #[must_use]
    pub const fn computer_pairing(&self) -> &ComputerPairing {
        &self.pairing.shown
    }

    fn show_pairing(&mut self, next: ComputerPairing) {
        if self.pairing.shown != next {
            self.pairing.shown = next;
            self.changed();
        }
    }

    pub fn open_computer_pairing(&mut self) {
        self.show_pairing(ComputerPairing::Entering);
    }

    pub fn close_computer_pairing(&mut self) {
        self.show_pairing(ComputerPairing::Closed);
    }

    pub fn retype_computer_code(&mut self) {
        if matches!(self.pairing.shown, ComputerPairing::Failed(_)) {
            self.show_pairing(ComputerPairing::Entering);
        }
    }

    pub fn pair_computer(&mut self, code: &str) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let code = artisan_account::normalise_code(code);
        let known: BTreeSet<String> = self
            .machines()
            .into_iter()
            .map(|machine| machine.id)
            .collect();
        self.pairing.generation += 1;
        let generation = self.pairing.generation;
        let (http, sender) = (self.http.clone(), self.delivery.sender());
        self.pairing.task = Some(AbortOnDropHandle::new(runtime().spawn(async move {
            let step = match http.claim_enrollment(&session, &code).await {
                Ok(_) => {
                    sender
                        .offer(Message::Pairing(generation, PairingStep::Claimed))
                        .await;
                    joined(&http, &session, &known).await
                }
                Err(source) => PairingStep::Failed(PairComputerError::Claim(source)),
            };
            sender.offer(Message::Pairing(generation, step)).await;
        })));
        self.show_pairing(ComputerPairing::Claiming);
    }

    pub(super) fn paired(&mut self, step: PairingStep) {
        let showing = matches!(
            self.pairing.shown,
            ComputerPairing::Claiming | ComputerPairing::AwaitingApproval
        );
        match step {
            PairingStep::Claimed => {
                if showing {
                    self.show_pairing(ComputerPairing::AwaitingApproval);
                }
            }
            PairingStep::Joined => {
                self.pairing.task = None;
                if showing {
                    self.close_computer_pairing();
                }
                self.refresh();
            }
            PairingStep::Failed(error) => {
                self.pairing.task = None;
                tracing::warn!(
                    error = %::diagnostics::chain(&error),
                    "couldn't add a computer to the account"
                );
                if showing {
                    self.show_pairing(ComputerPairing::Failed(Problem::caused_by(
                        error.headline(),
                        &error,
                    )));
                }
            }
        }
    }

    pub(super) fn forget_pairing(&mut self) {
        self.pairing.task = None;
        self.pairing.generation += 1;
        self.pairing.shown = ComputerPairing::Closed;
    }
}
