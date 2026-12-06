use crate::command::Command;
use crate::pairings::{self, Codes, Matched, Pairing, Proofs};
use crate::wire::{CallId, Failure, Outcome, PairRequest, Refusal, ThreadRef, ToBrowser};
use artisan_api::{
    BrowserConnection, BrowserId, BrowserPairCode, Browsers, Event, ListenProblem, PairedBrowser,
    ThreadId, Timestamp,
};
use forge_runs::Hub;
use forge_store::SecretUpdate;
use serde_json::Value;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub(crate) const PAIRINGS_KEY: &str = "browser_pairings";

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
pub enum PairCodeError {
    #[error("draw a browser pairing code")]
    Random(#[source] getrandom::Error),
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
    #[error("issue a key for the new browser")]
    Random(#[source] getrandom::Error),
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
        "No browser is paired. Ask the user to install the Artisan extension and pair it in the Artisan Editor: Settings → Extensions → Browser."
    )]
    NonePaired,
    #[error(
        "The paired browser isn't connected. Ask the user to open it; the Artisan extension connects by itself."
    )]
    Offline,
    #[error(
        "{name}, the browser that holds this thread's tabs, isn't connected. Ask the user to open it; the Artisan extension connects by itself. If they no longer use it, they can remove it in Settings → Extensions → Browser and this thread moves to another browser."
    )]
    Away { browser: BrowserId, name: String },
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
    codes: Codes,
    calls: HashMap<CallId, PendingCall>,
    working_in: HashMap<ThreadId, BrowserId>,
}

#[derive(Debug)]
struct Inner {
    hub: Hub,
    address: SocketAddr,
    forge_version: String,
    writes: tokio::sync::Mutex<()>,
    state: Mutex<State>,
    next: AtomicU64,
    revision: AtomicU64,
}

#[derive(Clone, Debug)]
pub struct Broker(Arc<Inner>);

pub(crate) struct Admitted {
    pub(crate) browser: BrowserId,
    pub(crate) session: u64,
    pub(crate) outbox: mpsc::UnboundedReceiver<String>,
    pub(crate) revoked: CancellationToken,
    pub(crate) welcome: String,
}

pub(crate) enum Admission {
    Admitted(Admitted),
    Refused(Refusal, &'static str),
}

pub(crate) enum Challenge {
    Issued { forge_nonce: String, proofs: Proofs },
    Refused(Refusal, &'static str),
}

impl Broker {
    #[must_use]
    pub fn new(hub: Hub, address: SocketAddr, forge_version: String) -> Self {
        Self(Arc::new(Inner {
            hub,
            address,
            forge_version,
            writes: tokio::sync::Mutex::new(()),
            state: Mutex::new(State {
                listener: Listener::Starting,
                pairings: Vec::new(),
                live: HashMap::new(),
                codes: Codes::default(),
                calls: HashMap::new(),
                working_in: HashMap::new(),
            }),
            next: AtomicU64::new(1),
            revision: AtomicU64::new(1),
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
            Some(text) => serde_json::from_str(&text).map_err(LoadPairingsError::Parse),
        }
    }

    async fn rewrite<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Vec<Pairing>) -> T + Send + 'static,
    ) -> Result<(Vec<Pairing>, T), SavePairingsError> {
        self.0
            .hub
            .store()
            .update_secret(PAIRINGS_KEY, move |stored| {
                let parsed = stored.map_or_else(
                    || Ok(Vec::new()),
                    |text| serde_json::from_str::<Vec<Pairing>>(&text),
                );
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
        let offered = !self.state().pairings.is_empty();
        self.0.hub.offer_browser(offered);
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

    pub fn pair_code(&self) -> Result<BrowserPairCode, PairCodeError> {
        let code = pairings::new_code().map_err(PairCodeError::Random)?;
        let expires_at = self.state().codes.hold(&code, artisan_api::now());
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
            state.working_in.retain(|_, pinned| pinned != browser);
            fail_calls(&mut state, browser, None);
        }
        self.changed();
        Ok(())
    }

    pub(crate) async fn admit_pair(&self, request: PairRequest) -> Result<Admission, AdmitError> {
        if !pairings::is_nonce(&request.nonce) {
            return Ok(Admission::Refused(
                Refusal::Malformed,
                "Pair with a fresh 32-byte nonce.",
            ));
        }
        let _writing = self.0.writes.lock().await;
        let now = artisan_api::now();
        let matched = self
            .state()
            .codes
            .matching(&request.nonce, &request.code_proof, now);
        let code = match matched {
            Matched::Open(code) => code,
            Matched::Wrong => {
                return Ok(Admission::Refused(
                    Refusal::BadCode,
                    "That pairing code isn't one this Forge gave out. Pair a browser again in the Artisan Editor.",
                ));
            }
            Matched::Expired => {
                return Ok(Admission::Refused(
                    Refusal::ExpiredCode,
                    "That pairing code expired. Pair a browser again in the Artisan Editor.",
                ));
            }
        };
        let issued = pairings::issue(&request.name, now).map_err(AdmitError::Random)?;
        let browser = issued.pairing.id.clone();
        let pairing = issued.pairing;
        let previous = request.replaces;
        let (pairings, replaced) = self
            .rewrite(move |pairings| {
                let replaced =
                    previous.filter(|old| pairings.iter().any(|pairing| pairing.id == *old));
                pairings.retain(|pairing| Some(&pairing.id) != replaced.as_ref());
                pairings.push(pairing);
                replaced
            })
            .await
            .map_err(|source| AdmitError::Save {
                browser: browser.clone(),
                source,
            })?;
        let welcome = ToBrowser::Paired {
            browser: &browser,
            key: &issued.key,
            forge_version: &self.0.forge_version,
            proof: &code.paired_proof(&request.nonce, &issued.key),
        }
        .encode();
        let admitted = {
            let mut state = self.state();
            state.codes.spend(&code);
            if let Some(old) = &replaced {
                state.live.remove(old);
                fail_calls(&mut state, old, None);
                state
                    .working_in
                    .values_mut()
                    .filter(|pinned| *pinned == old)
                    .for_each(|pinned| *pinned = browser.clone());
            }
            state.pairings = pairings;
            go_live(
                &mut state,
                self.next(),
                browser.clone(),
                request.product,
                welcome,
            )
        };
        tracing::info!(%browser, replaced = ?replaced, session = admitted.session, "browser paired and connected");
        self.changed();
        Ok(Admission::Admitted(admitted))
    }

    pub(crate) async fn challenge(
        &self,
        browser: &BrowserId,
        browser_nonce: &str,
    ) -> Result<Challenge, AdmitError> {
        if !pairings::is_nonce(browser_nonce) {
            return Ok(Challenge::Refused(
                Refusal::Malformed,
                "Say hello with a fresh 32-byte nonce.",
            ));
        }
        let found = {
            let _writing = self.0.writes.lock().await;
            let stored = self.stored().await.map_err(|source| AdmitError::Load {
                browser: browser.clone(),
                source,
            })?;
            let found = stored
                .iter()
                .find(|pairing| pairing.id == *browser)
                .cloned();
            self.refresh(stored);
            found
        };
        let Some(pairing) = found else {
            return Ok(Challenge::Refused(
                Refusal::Unpaired,
                "This browser isn't paired with this Forge anymore. Pair it again in the Artisan Editor.",
            ));
        };
        let forge_nonce = pairings::new_nonce().map_err(AdmitError::Random)?;
        let proofs = pairing.proofs(browser_nonce, &forge_nonce);
        Ok(Challenge::Issued {
            forge_nonce,
            proofs,
        })
    }

    fn refresh(&self, stored: Vec<Pairing>) {
        let changed = {
            let mut state = self.state();
            let changed = state.pairings != stored;
            let revoked: Vec<BrowserId> = state
                .live
                .keys()
                .filter(|live| !stored.iter().any(|pairing| pairing.id == **live))
                .cloned()
                .collect();
            for browser in &revoked {
                state.live.remove(browser);
                fail_calls(&mut state, browser, None);
            }
            state
                .working_in
                .retain(|_, pinned| stored.iter().any(|pairing| pairing.id == *pinned));
            state.pairings = stored;
            changed || !revoked.is_empty()
        };
        if changed {
            self.changed();
        }
    }

    pub(crate) fn admit_proven(
        &self,
        browser: &BrowserId,
        proofs: &Proofs,
        given: &str,
        product: String,
    ) -> Admission {
        if !proofs.accepts(given) {
            return Admission::Refused(
                Refusal::BadKey,
                "This browser's key doesn't match. Pair it again in the Artisan Editor.",
            );
        }
        let welcome = ToBrowser::Welcome {
            forge_version: &self.0.forge_version,
        }
        .encode();
        let session = self.next();
        let admitted = {
            let mut state = self.state();
            if !state.pairings.iter().any(|pairing| pairing.id == *browser) {
                return Admission::Refused(
                    Refusal::Unpaired,
                    "This browser isn't paired with this Forge anymore. Pair it again in the Artisan Editor.",
                );
            }
            go_live(&mut state, session, browser.clone(), product, welcome)
        };
        tracing::info!(%browser, session, "browser connected");
        self.changed();
        Admission::Admitted(admitted)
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
            Ok(pairings) => self.refresh(pairings),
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
        let now = artisan_api::now();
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
            let browser = browser_for(&state, thread)?;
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
            state.working_in.insert(thread.clone(), browser.clone());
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

fn go_live(
    state: &mut State,
    session: u64,
    browser: BrowserId,
    product: String,
    welcome: String,
) -> Admitted {
    let (outbox, receiver) = mpsc::unbounded_channel();
    let revoked = CancellationToken::new();
    fail_calls(state, &browser, None);
    state.live.insert(
        browser.clone(),
        Live {
            session,
            since: artisan_api::now(),
            product,
            outbox,
            revoked: revoked.clone(),
        },
    );
    Admitted {
        browser,
        session,
        outbox: receiver,
        revoked,
        welcome,
    }
}

fn browser_for(state: &State, thread: &ThreadId) -> Result<BrowserId, CallError> {
    let pinned = state
        .working_in
        .get(thread)
        .and_then(|browser| state.pairings.iter().find(|pairing| pairing.id == *browser));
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
