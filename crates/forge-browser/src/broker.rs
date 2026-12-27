use crate::command::Command;
use crate::keys::{
    BrowserIdentity, ForgeIdentity, Greeting, IdentityError, KeyShapeError, PairOffer, PeerShare,
    RandomError, Session, SessionError, Share, Signature,
};
use crate::pairings::{self, HeldCode, Matched, Pairing};
use crate::peers::{ServedCalls, Standing};
use crate::wire::{
    CallId, Failure, HelloRequest, Outcome, PairRequest, Refusal, ThreadRef, ToBrowser,
};
use artisan_api::{
    BrowserConnection, BrowserId, BrowserPairCode, Browsers, Event, ListenProblem, PairedBrowser,
    ThreadId, Timestamp,
};
use forge_runs::Hub;
use forge_store::SecretUpdate;
use serde_json::Value;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub(crate) const PAIRINGS_KEY: &str = "browser_pairings";
const CODES_KEY: &str = "browser_pair_codes";
const IDENTITY_KEY: &str = "browser_forge_identity";
const PIN_IDLE_MS: Timestamp = 60 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum LoadPairingsError {
    #[error("read the paired browsers")]
    Read(#[source] forge_store::ReadSecretError),
    #[error("parse the paired browsers")]
    Parse(#[source] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum SavePairingsError {
    #[error("parse the paired browsers before changing them")]
    Parse(#[source] serde_json::Error),
    #[error("save the paired browsers")]
    Save(#[source] forge_store::SetSecretError),
}

#[derive(Debug, thiserror::Error)]
pub enum CodesError {
    #[error("read the open pairing codes")]
    Read(#[source] forge_store::ReadSecretError),
    #[error("parse the open pairing codes")]
    Parse(#[source] serde_json::Error),
    #[error("save the open pairing codes")]
    Save(#[source] forge_store::SetSecretError),
}

#[derive(Debug, thiserror::Error)]
pub enum PairCodeError {
    #[error("draw a browser pairing code")]
    Random(#[source] getrandom::Error),
    #[error("hold the new browser pairing code")]
    Hold(#[source] CodesError),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum LoadIdentityError {
    #[error("make Forge's browser identity")]
    Make(#[source] IdentityError),
    #[error("store Forge's browser identity")]
    Store(#[source] forge_store::SetSecretError),
    #[error("read Forge's stored browser identity")]
    Read(#[source] IdentityError),
}

#[derive(Debug, thiserror::Error)]
pub enum RemoveBrowserError {
    #[error("no browser {browser} is paired")]
    Unknown { browser: BrowserId },
    #[error("unpair browser {browser}")]
    Save {
        browser: BrowserId,
        #[source]
        source: SavePairingsError,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AdmitError {
    #[error("draw a key share for browser {browser}")]
    Random {
        browser: BrowserId,
        #[source]
        source: RandomError,
    },
    #[error("load Forge's browser identity to admit {browser}")]
    Identity {
        browser: BrowserId,
        #[source]
        source: LoadIdentityError,
    },
    #[error("check the pairing code offered by browser {browser}")]
    Codes {
        browser: BrowserId,
        #[source]
        source: CodesError,
    },
    #[error("spend the pairing code browser {browser} offered")]
    Spend {
        browser: BrowserId,
        #[source]
        source: CodesError,
    },
    #[error("read the paired browsers before adding {browser}")]
    Load {
        browser: BrowserId,
        #[source]
        source: LoadPairingsError,
    },
    #[error("remember the new browser {browser}")]
    Save {
        browser: BrowserId,
        #[source]
        source: SavePairingsError,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error(
        "No browser is paired. Ask the user to install Artisan Editor for Browsers and pair it in Settings → Browser."
    )]
    NonePaired,
    #[error(
        "The paired browser isn't connected. Ask the user to open it; the extension connects by itself."
    )]
    Offline,
    #[error(
        "{name}, the browser that holds this thread's tabs, isn't connected. Ask the user to open it; the extension connects by itself. If they no longer use it, they can remove it in Settings → Browser and this thread moves to another browser."
    )]
    Away { browser: BrowserId, name: String },
    #[error("browser {browser} isn't paired with this Forge anymore")]
    Gone { browser: BrowserId },
    #[error(
        "Forge is updating and this run belongs to the Forge that is shutting down; the browser now talks to the new Forge. Use the browser again in your next turn."
    )]
    Updating,
    #[error("read the paired browsers before calling one")]
    Load(#[source] LoadPairingsError),
    #[error("browser {browser} disconnected before answering call {call}")]
    Disconnected { browser: BrowserId, call: CallId },
    #[error("browser {browser} didn't answer call {call} within {} s", within.as_secs())]
    TimedOut {
        browser: BrowserId,
        call: CallId,
        within: std::time::Duration,
    },
    #[error("browser {browser} refused call {call}")]
    Failed {
        browser: BrowserId,
        call: CallId,
        #[source]
        failure: Failure,
    },
}

#[derive(Debug)]
enum Listener {
    Starting,
    Listening { bound: SocketAddr },
    Unavailable { problem: ListenProblem },
    Retired,
}

#[derive(Debug)]
struct Pin {
    browser: BrowserId,
    used_at: Timestamp,
}

#[derive(Debug)]
struct Live {
    session: u64,
    since: Timestamp,
    product: String,
    outbox: mpsc::UnboundedSender<String>,
    revoked: CancellationToken,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.revoked.cancel();
    }
}

#[derive(Debug)]
struct PendingCall {
    browser: BrowserId,
    session: u64,
    answer: oneshot::Sender<Outcome>,
}

#[derive(Debug)]
struct State {
    listener: Listener,
    pairings: Vec<Pairing>,
    live: HashMap<BrowserId, Live>,
    calls: HashMap<CallId, PendingCall>,
    working_in: HashMap<ThreadId, Pin>,
}

impl State {
    fn replace_pairings(&mut self, stored: Vec<Pairing>) -> bool {
        let changed = self.pairings != stored;
        let revoked: Vec<BrowserId> = self
            .live
            .keys()
            .filter(|live| !stored.iter().any(|pairing| pairing.id == **live))
            .cloned()
            .collect();
        for browser in &revoked {
            self.live.remove(browser);
            fail_calls(self, browser, None);
        }
        self.working_in
            .retain(|_, pin| stored.iter().any(|pairing| pairing.id == pin.browser));
        self.pairings = stored;
        changed || !revoked.is_empty()
    }
}

#[derive(Debug)]
struct Inner {
    hub: Hub,
    address: SocketAddr,
    forge_version: String,
    identity: tokio::sync::OnceCell<Arc<ForgeIdentity>>,
    writes: tokio::sync::Mutex<()>,
    state: Mutex<State>,
    next: AtomicU64,
    revision: AtomicU64,
    elsewhere: AtomicBool,
    peer_calls: ServedCalls,
}

#[derive(Clone, Debug)]
pub struct Broker(Arc<Inner>);

pub(crate) struct Admitted {
    pub(crate) browser: BrowserId,
    pub(crate) session: u64,
    pub(crate) outbox: mpsc::UnboundedReceiver<String>,
    pub(crate) revoked: CancellationToken,
    pub(crate) keys: Session,
    pub(crate) in_clear: Option<String>,
    pub(crate) welcome: String,
}

pub(crate) enum Admission {
    Admitted(Box<Admitted>),
    Refused(Refusal, &'static str),
}

pub(crate) struct Issued {
    browser: BrowserId,
    identity: BrowserIdentity,
    theirs: PeerShare,
    ours: Share,
    greeting: Greeting,
    product: String,
    pub(crate) frame: String,
}

pub(crate) enum Challenge {
    Issued(Box<Issued>),
    Refused(Refusal, &'static str),
}

fn offered_keys(request: &PairRequest) -> Result<(PeerShare, BrowserIdentity), Admission> {
    let share = PeerShare::parse(&request.share).map_err(|error| malformed("key share", &error))?;
    let identity =
        BrowserIdentity::parse(&request.identity).map_err(|error| malformed("identity", &error))?;
    Ok((share, identity))
}

fn malformed(what: &str, error: &KeyShapeError) -> Admission {
    tracing::info!("a browser's {what} {error}");
    Admission::Refused(
        Refusal::Malformed,
        "The extension sent a key Forge can't read.",
    )
}

impl Broker {
    #[must_use]
    pub fn new(hub: Hub, address: SocketAddr, forge_version: String) -> Self {
        Self(Arc::new(Inner {
            hub,
            address,
            forge_version,
            identity: tokio::sync::OnceCell::new(),
            writes: tokio::sync::Mutex::new(()),
            state: Mutex::new(State {
                listener: Listener::Starting,
                pairings: Vec::new(),
                live: HashMap::new(),
                calls: HashMap::new(),
                working_in: HashMap::new(),
            }),
            next: AtomicU64::new(1),
            revision: AtomicU64::new(1),
            elsewhere: AtomicBool::new(false),
            peer_calls: ServedCalls::default(),
        }))
    }

    #[must_use]
    pub fn revision(&self) -> u64 {
        self.0.revision.load(Ordering::Acquire)
    }

    #[must_use]
    pub(crate) fn address(&self) -> SocketAddr {
        self.0.address
    }

    pub(crate) fn peer_calls(&self) -> &ServedCalls {
        &self.0.peer_calls
    }

    pub(crate) fn offer_elsewhere(&self, paired: bool) {
        self.0.elsewhere.store(paired, Ordering::Release);
        self.offer();
    }

    fn offer(&self) {
        let here = !self.state().pairings.is_empty();
        self.0
            .hub
            .offer_browser(here || self.0.elsewhere.load(Ordering::Acquire));
    }

    pub(crate) fn standing(&self, thread: &ThreadId) -> Standing {
        let browsers = self.for_peers();
        let now = self.now();
        let state = self.state();
        if matches!(state.listener, Listener::Retired) {
            return Standing::Retired;
        }
        let working_in = state
            .working_in
            .get(thread)
            .filter(|pin| now.saturating_sub(pin.used_at) < PIN_IDLE_MS)
            .map(|pin| pin.browser.clone());
        Standing::Serving {
            browsers,
            working_in,
        }
    }

    pub(crate) fn now(&self) -> Timestamp {
        self.0.hub.store().now()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> u64 {
        self.0.next.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn load(&self) -> Result<(), LoadPairingsError> {
        let pairings = self.stored().await?;
        self.state().pairings = pairings;
        self.changed();
        Ok(())
    }

    async fn stored(&self) -> Result<Vec<Pairing>, LoadPairingsError> {
        let stored = self
            .0
            .hub
            .store()
            .secret(PAIRINGS_KEY)
            .await
            .map_err(LoadPairingsError::Read)?;
        match stored {
            None => Ok(Vec::new()),
            Some(text) => pairings::parse(&text).map_err(LoadPairingsError::Parse),
        }
    }

    async fn identity(&self) -> Result<Arc<ForgeIdentity>, LoadIdentityError> {
        self.0
            .identity
            .get_or_try_init(|| async {
                let fresh = ForgeIdentity::generate().map_err(LoadIdentityError::Make)?;
                let stored = self
                    .0
                    .hub
                    .store()
                    .secret_or_insert(IDENTITY_KEY, fresh)
                    .await
                    .map_err(LoadIdentityError::Store)?;
                ForgeIdentity::from_stored(&stored)
                    .map(Arc::new)
                    .map_err(LoadIdentityError::Read)
            })
            .await
            .cloned()
    }

    async fn open_codes(&self) -> Result<Vec<HeldCode>, CodesError> {
        let stored = self
            .0
            .hub
            .store()
            .secret(CODES_KEY)
            .await
            .map_err(CodesError::Read)?;
        stored.map_or_else(
            || Ok(Vec::new()),
            |text| serde_json::from_str(&text).map_err(CodesError::Parse),
        )
    }

    async fn change_codes<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Vec<HeldCode>) -> T + Send + 'static,
    ) -> Result<T, CodesError> {
        self.0
            .hub
            .store()
            .update_secret(CODES_KEY, move |stored| {
                let parsed = stored.map_or_else(
                    || Ok(Vec::new()),
                    |text| serde_json::from_str::<Vec<HeldCode>>(&text),
                );
                match parsed {
                    Err(error) => SecretUpdate::Keep(Err(error)),
                    Ok(mut held) => {
                        let outcome = change(&mut held);
                        let text = serde_json::to_string(&held)
                            .expect("invariant: open pairing codes always serialize to JSON");
                        SecretUpdate::Write {
                            value: Some(text),
                            outcome: Ok(outcome),
                        }
                    }
                }
            })
            .await
            .map_err(CodesError::Save)?
            .map_err(CodesError::Parse)
    }

    async fn rewrite<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Vec<Pairing>) -> T + Send + 'static,
    ) -> Result<(Vec<Pairing>, T), SavePairingsError> {
        self.0
            .hub
            .store()
            .update_secret(PAIRINGS_KEY, move |stored| {
                let parsed = stored.map_or_else(|| Ok(Vec::new()), |text| pairings::parse(&text));
                match parsed {
                    Err(error) => SecretUpdate::Keep(Err(error)),
                    Ok(mut pairings) => {
                        let before = pairings.clone();
                        let outcome = change(&mut pairings);
                        if pairings == before {
                            SecretUpdate::Keep(Ok((pairings, outcome)))
                        } else {
                            let text = serde_json::to_string(&pairings)
                                .expect("invariant: paired browsers always serialize to JSON");
                            SecretUpdate::Write {
                                value: Some(text),
                                outcome: Ok((pairings, outcome)),
                            }
                        }
                    }
                }
            })
            .await
            .map_err(SavePairingsError::Save)?
            .map_err(SavePairingsError::Parse)
    }

    #[must_use]
    pub fn browsers(&self) -> Browsers {
        let state = self.state();
        let address = match &state.listener {
            Listener::Listening { bound } => bound.to_string(),
            Listener::Starting | Listener::Unavailable { .. } | Listener::Retired => {
                self.0.address.to_string()
            }
        };
        let paired = state
            .pairings
            .iter()
            .map(|pairing| PairedBrowser {
                id: pairing.id.clone(),
                name: pairing.name.clone(),
                icon: pairing.icon.clone(),
                paired_at: pairing.paired_at,
                connection: state.live.get(&pairing.id).map_or(
                    BrowserConnection::Offline {
                        last_seen: pairing.last_seen,
                    },
                    |live| BrowserConnection::Connected {
                        since: live.since,
                        product: live.product.clone(),
                    },
                ),
            })
            .collect();
        match &state.listener {
            Listener::Starting | Listener::Retired => Browsers::Starting { address },
            Listener::Listening { .. } => Browsers::Listening { address, paired },
            Listener::Unavailable { problem } => Browsers::Unavailable {
                address,
                problem: problem.clone(),
                paired,
            },
        }
    }

    fn changed(&self) {
        self.offer();
        let revision = self.0.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.0.hub.store().publish_live(Event::Browsers {
            browsers: self.browsers(),
            revision: Some(revision),
        });
    }

    pub(crate) fn listening(&self, bound: SocketAddr) {
        self.state().listener = Listener::Listening { bound };
        self.changed();
    }

    pub(crate) fn retired(&self) {
        let mut state = self.state();
        state.listener = Listener::Retired;
        state.live.clear();
        state.calls.clear();
        drop(state);
        self.changed();
    }

    pub(crate) fn unavailable(&self, problem: ListenProblem) {
        let mut state = self.state();
        if matches!(&state.listener, Listener::Unavailable { problem: held } if *held == problem) {
            return;
        }
        state.listener = Listener::Unavailable { problem };
        drop(state);
        self.changed();
    }

    pub async fn pair_code(&self) -> Result<BrowserPairCode, PairCodeError> {
        let code = pairings::new_code().map_err(PairCodeError::Random)?;
        let now = self.now();
        let held = HeldCode::new(&code, now);
        let expires_at = self
            .change_codes(move |open| pairings::hold(open, held, now))
            .await
            .map_err(PairCodeError::Hold)?;
        Ok(BrowserPairCode {
            code,
            address: self.browsers().address().to_owned(),
            expires_at,
        })
    }

    pub async fn remove(&self, browser: &BrowserId) -> Result<(), RemoveBrowserError> {
        let _writing = self.0.writes.lock().await;
        let gone = browser.clone();
        let (remaining, found) = self
            .rewrite(move |pairings| {
                let before = pairings.len();
                pairings.retain(|pairing| pairing.id != gone);
                pairings.len() != before
            })
            .await
            .map_err(|source| RemoveBrowserError::Save {
                browser: browser.clone(),
                source,
            })?;
        if !found {
            self.refresh(remaining);
            return Err(RemoveBrowserError::Unknown {
                browser: browser.clone(),
            });
        }
        {
            let mut state = self.state();
            state.pairings = remaining;
            state.live.remove(browser);
            state.working_in.retain(|_, pin| pin.browser != *browser);
            fail_calls(&mut state, browser, None);
        }
        self.changed();
        Ok(())
    }

    pub(crate) async fn admit_pair(&self, request: PairRequest) -> Result<Admission, AdmitError> {
        let (theirs, identity) = match offered_keys(&request) {
            Ok(keys) => keys,
            Err(refused) => return Ok(refused),
        };
        let browser = BrowserId::new();
        let _writing = self.0.writes.lock().await;
        let now = self.now();
        let offer = PairOffer {
            share: &theirs,
            identity: &identity,
        };
        let code = match self
            .offered_code(&browser, &offer, &request.code_proof, now)
            .await?
        {
            Ok(code) => code,
            Err(refused) => return Ok(refused),
        };
        let forge = self
            .identity()
            .await
            .map_err(|source| AdmitError::Identity {
                browser: browser.clone(),
                source,
            })?;
        let ours = Share::fresh().map_err(|source| AdmitError::Random {
            browser: browser.clone(),
            source,
        })?;
        let ours_encoded = ours.encoded();
        let (proof, keys) = match offer.accept(code.key(), &browser, &forge, ours) {
            Ok(accepted) => accepted,
            Err(SessionError::Share) => {
                return Ok(Admission::Refused(
                    Refusal::Malformed,
                    "The extension's key share isn't a point Forge can use.",
                ));
            }
        };
        let pairing = Pairing {
            id: browser.clone(),
            name: crate::presentation::fallback(&request.product),
            icon: None,
            identity,
            paired_at: now,
            last_seen: now,
        };
        self.spend(&browser, code, now).await?;
        let (stored, replaced) = self.remember(pairing, request.replaces).await?;
        let in_clear = ToBrowser::Paired {
            browser: &browser,
            forge: forge.public(),
            share: &ours_encoded,
            proof: &proof,
        }
        .encode();
        let admitted = {
            let mut state = self.state();
            if let Some(old) = &replaced {
                state.live.remove(old);
                fail_calls(&mut state, old, None);
                state
                    .working_in
                    .values_mut()
                    .filter(|pin| pin.browser == *old)
                    .for_each(|pin| pin.browser = browser.clone());
            }
            state.pairings = stored;
            go_live(
                &mut state,
                Entry {
                    session: self.next(),
                    since: self.now(),
                    browser: browser.clone(),
                    product: request.product,
                    keys,
                    in_clear: Some(in_clear),
                    welcome: self.welcome(),
                },
            )
        };
        tracing::info!(%browser, replaced = ?replaced, session = admitted.session, "browser paired and connected");
        self.changed();
        Ok(Admission::Admitted(Box::new(admitted)))
    }

    async fn remember(
        &self,
        pairing: Pairing,
        previous: Option<BrowserId>,
    ) -> Result<(Vec<Pairing>, Option<BrowserId>), AdmitError> {
        let browser = pairing.id.clone();
        self.rewrite(move |pairings| {
            let replaced = previous.filter(|old| pairings.iter().any(|held| held.id == *old));
            pairings.retain(|held| Some(&held.id) != replaced.as_ref());
            pairings.push(pairing);
            replaced
        })
        .await
        .map_err(|source| AdmitError::Save { browser, source })
    }

    async fn spend(
        &self,
        browser: &BrowserId,
        code: HeldCode,
        now: Timestamp,
    ) -> Result<(), AdmitError> {
        self.change_codes(move |open| pairings::spend(open, &code, now))
            .await
            .map_err(|source| AdmitError::Spend {
                browser: browser.clone(),
                source,
            })
    }

    async fn offered_code(
        &self,
        browser: &BrowserId,
        offer: &PairOffer<'_>,
        given: &str,
        now: Timestamp,
    ) -> Result<Result<HeldCode, Admission>, AdmitError> {
        let open = self
            .open_codes()
            .await
            .map_err(|source| AdmitError::Codes {
                browser: browser.clone(),
                source,
            })?;
        Ok(match pairings::matching(&open, offer, given, now) {
            Matched::Open(code) => Ok(code),
            Matched::Wrong => Err(Admission::Refused(
                Refusal::BadCode,
                "That pairing code isn't one this Forge gave out. Pair a browser again in the Artisan Editor.",
            )),
            Matched::Expired => Err(Admission::Refused(
                Refusal::ExpiredCode,
                "That pairing code expired. Pair a browser again in the Artisan Editor.",
            )),
        })
    }

    fn welcome(&self) -> String {
        ToBrowser::Welcome {
            forge_version: &self.0.forge_version,
        }
        .encode()
    }

    pub(crate) async fn challenge(&self, hello: HelloRequest) -> Result<Challenge, AdmitError> {
        let theirs = match PeerShare::parse(&hello.share) {
            Ok(share) => share,
            Err(error) => {
                tracing::info!(browser = %hello.browser, "a browser's key share {error}");
                return Ok(Challenge::Refused(
                    Refusal::Malformed,
                    "The extension sent a key Forge can't read.",
                ));
            }
        };
        let found = {
            let _writing = self.0.writes.lock().await;
            let stored = self.stored().await.map_err(|source| AdmitError::Load {
                browser: hello.browser.clone(),
                source,
            })?;
            let found = stored
                .iter()
                .find(|pairing| pairing.id == hello.browser)
                .map(|pairing| pairing.identity.clone());
            self.refresh(stored);
            found
        };
        let Some(identity) = found else {
            return Ok(Challenge::Refused(
                Refusal::Unpaired,
                "This browser isn't paired with this Forge anymore. Pair it again in the Artisan Editor.",
            ));
        };
        let forge = self
            .identity()
            .await
            .map_err(|source| AdmitError::Identity {
                browser: hello.browser.clone(),
                source,
            })?;
        let ours = Share::fresh().map_err(|source| AdmitError::Random {
            browser: hello.browser.clone(),
            source,
        })?;
        let greeting = Greeting::new(&hello.browser, &identity, &theirs, &forge, &ours);
        let signature = greeting
            .forge_signature(&forge)
            .map_err(|source| AdmitError::Random {
                browser: hello.browser.clone(),
                source,
            })?;
        let frame = ToBrowser::Challenge {
            share: &ours.encoded(),
            signature: &signature.encoded(),
        }
        .encode();
        Ok(Challenge::Issued(Box::new(Issued {
            browser: hello.browser,
            identity,
            theirs,
            ours,
            greeting,
            product: hello.product,
            frame,
        })))
    }

    fn refresh(&self, stored: Vec<Pairing>) {
        let changed = self.state().replace_pairings(stored);
        if changed {
            self.changed();
        }
    }

    pub(crate) fn admit_proven(&self, issued: Issued, given: &str) -> Admission {
        let Issued {
            browser,
            identity,
            theirs,
            ours,
            greeting,
            product,
            ..
        } = issued;
        let proven = match Signature::parse(given) {
            Ok(signature) => greeting.browser_signed(&identity, &signature),
            Err(error) => {
                tracing::info!(%browser, "a browser's signature {error}");
                false
            }
        };
        if !proven {
            return Admission::Refused(
                Refusal::BadKey,
                "This browser's key doesn't match. Pair it again in the Artisan Editor.",
            );
        }
        let keys = match greeting.agree(ours, &theirs) {
            Ok(keys) => keys,
            Err(SessionError::Share) => {
                return Admission::Refused(
                    Refusal::Malformed,
                    "The extension's key share isn't a point Forge can use.",
                );
            }
        };
        let session = self.next();
        let admitted = {
            let mut state = self.state();
            if !state.pairings.iter().any(|pairing| pairing.id == browser) {
                return Admission::Refused(
                    Refusal::Unpaired,
                    "This browser isn't paired with this Forge anymore. Pair it again in the Artisan Editor.",
                );
            }
            go_live(
                &mut state,
                Entry {
                    session,
                    since: self.now(),
                    browser: browser.clone(),
                    product,
                    keys,
                    in_clear: None,
                    welcome: self.welcome(),
                },
            )
        };
        tracing::info!(%browser, session, "browser connected");
        self.changed();
        Admission::Admitted(Box::new(admitted))
    }

    pub(crate) fn answered(&self, browser: &BrowserId, session: u64, id: CallId, outcome: Outcome) {
        let mut state = self.state();
        let ours = state
            .calls
            .get(&id)
            .is_some_and(|call| call.browser == *browser && call.session == session);
        if !ours {
            tracing::debug!(%browser, call = %id, "answer for a call that isn't waiting");
            return;
        }
        let call = state
            .calls
            .remove(&id)
            .expect("invariant: the call was found under the same lock");
        drop(state);
        if call.answer.send(outcome).is_err() {
            tracing::debug!(%browser, call = %id, "the caller stopped waiting before the answer");
        }
    }

    pub(crate) async fn identify(
        &self,
        browser: &BrowserId,
        session: u64,
        connection: crate::presentation::Connection,
    ) {
        let identified = crate::presentation::identify(connection).await;
        let _writing = self.0.writes.lock().await;
        let product = {
            let state = self.state();
            match state.live.get(browser) {
                Some(live) if live.session == session => live.product.clone(),
                Some(_) | None => return,
            }
        };
        let found = match identified {
            Ok(found) => Some(found),
            Err(error) => {
                tracing::debug!(%browser, session, "could not identify browser: {}", diagnostics::chain(&error));
                None
            }
        };
        let id = browser.clone();
        let updated = self
            .rewrite(move |pairings| {
                if let Some(pairing) = pairings.iter_mut().find(|held| held.id == id) {
                    pairing.identify(found, &product);
                }
            })
            .await;
        match updated {
            Ok((stored, ())) => self.refresh(stored),
            Err(error) => {
                tracing::warn!(%browser, session, "could not store the browser name and icon: {}", diagnostics::chain(&error));
            }
        }
    }

    pub(crate) async fn disconnected(&self, browser: &BrowserId, session: u64) {
        let ended = {
            let mut state = self.state();
            let current = state
                .live
                .get(browser)
                .is_some_and(|live| live.session == session);
            if current {
                state.live.remove(browser);
            }
            fail_calls(&mut state, browser, Some(session));
            current
        };
        if !ended {
            return;
        }
        tracing::info!(%browser, session, "browser disconnected");
        let _writing = self.0.writes.lock().await;
        match self.remember_last_seen(browser).await {
            Ok(pairings) => {
                self.state().replace_pairings(pairings);
            }
            Err(error) => tracing::warn!(
                %browser,
                "remember when the browser was last seen: {}",
                diagnostics::chain(&error)
            ),
        }
        self.changed();
    }

    async fn remember_last_seen(
        &self,
        browser: &BrowserId,
    ) -> Result<Vec<Pairing>, SavePairingsError> {
        let seen = browser.clone();
        let now = self.now();
        let (pairings, ()) = self
            .rewrite(move |pairings| {
                pairings
                    .iter_mut()
                    .filter(|pairing| pairing.id == seen)
                    .for_each(|pairing| pairing.last_seen = now);
            })
            .await?;
        Ok(pairings)
    }

    pub(crate) async fn call(
        &self,
        thread: &ThreadId,
        title: &str,
        chosen: Option<&BrowserId>,
        command: &Command,
    ) -> Result<Value, CallError> {
        {
            let _writing = self.0.writes.lock().await;
            let stored = self.stored().await.map_err(CallError::Load)?;
            self.refresh(stored);
        }
        let id = CallId(self.next());
        let (answer, answered) = oneshot::channel();
        let (browser, session) = {
            let mut state = self.state();
            if matches!(state.listener, Listener::Retired) {
                return Err(CallError::Updating);
            }
            if state.pairings.is_empty() {
                return Err(CallError::NonePaired);
            }
            let now = self.now();
            state
                .working_in
                .retain(|_, pin| now.saturating_sub(pin.used_at) < PIN_IDLE_MS);
            let browser = browser_for(&state, thread, chosen)?;
            let live = state
                .live
                .get(&browser)
                .expect("invariant: browser_for picks a connected browser");
            let session = live.session;
            let frame = ToBrowser::Call {
                id,
                thread: ThreadRef { id: thread, title },
                command,
            }
            .encode();
            if live.outbox.send(frame).is_err() {
                return Err(CallError::Disconnected { browser, call: id });
            }
            state.calls.insert(
                id,
                PendingCall {
                    browser: browser.clone(),
                    session,
                    answer,
                },
            );
            state.working_in.insert(
                thread.clone(),
                Pin {
                    browser: browser.clone(),
                    used_at: now,
                },
            );
            (browser, session)
        };
        let withdraw = Withdraw {
            armed: true,
            broker: self.clone(),
            browser: browser.clone(),
            session,
            id,
        };
        let within = command.answer_within();
        let outcome = tokio::time::timeout(within, answered).await;
        match outcome {
            Ok(Ok(Outcome::Ok(value))) => {
                withdraw.disarm();
                Ok(value)
            }
            Ok(Ok(Outcome::Failed(failure))) => {
                withdraw.disarm();
                Err(CallError::Failed {
                    browser,
                    call: id,
                    failure,
                })
            }
            Ok(Err(_dropped)) => {
                withdraw.disarm();
                Err(CallError::Disconnected { browser, call: id })
            }
            Err(_elapsed) => Err(CallError::TimedOut {
                browser,
                call: id,
                within,
            }),
        }
    }
}

fn fail_calls(state: &mut State, browser: &BrowserId, session: Option<u64>) {
    state.calls.retain(|_, call| {
        call.browser != *browser || session.is_some_and(|session| call.session != session)
    });
}

struct Withdraw {
    armed: bool,
    broker: Broker,
    browser: BrowserId,
    session: u64,
    id: CallId,
}

impl Withdraw {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for Withdraw {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut state = self.broker.state();
        state.calls.remove(&self.id);
        if let Some(live) = state
            .live
            .get(&self.browser)
            .filter(|live| live.session == self.session)
            && live
                .outbox
                .send(ToBrowser::Cancel { id: self.id }.encode())
                .is_err()
        {
            tracing::debug!(browser = %self.browser, call = %self.id, "the browser left before the call was withdrawn");
        }
    }
}

struct Entry {
    session: u64,
    since: Timestamp,
    browser: BrowserId,
    product: String,
    keys: Session,
    in_clear: Option<String>,
    welcome: String,
}

fn go_live(state: &mut State, entry: Entry) -> Admitted {
    let (outbox, receiver) = mpsc::unbounded_channel();
    let revoked = CancellationToken::new();
    fail_calls(state, &entry.browser, None);
    let previous = state.live.insert(
        entry.browser.clone(),
        Live {
            session: entry.session,
            since: entry.since,
            product: entry.product,
            outbox,
            revoked: revoked.clone(),
        },
    );
    if let Some(previous) = previous
        && previous
            .outbox
            .send(
                ToBrowser::Refused {
                    reason: Refusal::Replaced,
                    message: "Another browser profile connected with this pairing, so this one stepped aside. Pair this profile on its own in the Artisan Editor.",
                }
                .encode(),
            )
            .is_err()
    {
        tracing::debug!(browser = %entry.browser, session = previous.session, "the replaced connection had already ended");
    }
    Admitted {
        browser: entry.browser,
        session: entry.session,
        outbox: receiver,
        revoked,
        keys: entry.keys,
        in_clear: entry.in_clear,
        welcome: entry.welcome,
    }
}

fn browser_for(
    state: &State,
    thread: &ThreadId,
    chosen: Option<&BrowserId>,
) -> Result<BrowserId, CallError> {
    let paired = |id: &BrowserId| state.pairings.iter().find(|pairing| pairing.id == *id);
    let pinned = match chosen {
        Some(id) => Some(paired(id).ok_or_else(|| CallError::Gone {
            browser: id.clone(),
        })?),
        None => state
            .working_in
            .get(thread)
            .and_then(|pin| paired(&pin.browser)),
    };
    match pinned {
        Some(pairing) if state.live.contains_key(&pairing.id) => Ok(pairing.id.clone()),
        Some(pairing) => Err(CallError::Away {
            browser: pairing.id.clone(),
            name: pairing.name.clone(),
        }),
        None => state
            .live
            .iter()
            .max_by_key(|(_, live)| live.since)
            .map(|(browser, _)| browser.clone())
            .ok_or(CallError::Offline),
    }
}
