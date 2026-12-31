pub mod fleet;
pub mod machine_label;
pub mod passkeys;
pub mod plan;
pub mod public;
pub mod push;
pub mod settings;
pub mod telemetry;

use serde::{Deserialize, Serialize};

pub use self::plan::RelayQuota;
use crate::signin::{
    DesktopRedeemRequest, MagicFinalizeRequest, MagicFinalizeResponse, MagicRequest,
    MagicRequestResponse, MagicStatusRequest, MagicStatusResponse, PhoneSignInRequest,
};
pub use crate::signin::{
    FinalizeProof, MagicStatus, PhoneApproval, PhoneApprovalState, PhoneSignInResponse, SecondStep,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::signin::{RemoteRedeemRequest, RemoteRedeemResponse};

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteRedeemed {
    Pending,
    SignedIn(SessionToken),
}

#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(#[cfg(not(target_arch = "wasm32"))] artisan_api::Secret);

#[cfg(not(target_arch = "wasm32"))]
impl SessionToken {
    #[must_use]
    pub fn new(token: String) -> Self {
        Self(artisan_api::Secret::new(token))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.expose()
    }
}

#[cfg(target_arch = "wasm32")]
impl SessionToken {
    #[must_use]
    pub const fn browser_cookie() -> Self {
        Self()
    }
}

impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionToken(redacted)")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error("build the Core HTTP client")]
    Client(#[source] reqwest::Error),
    #[error("{action}: could not reach Core")]
    Transport {
        action: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("{action}: Core answered {status} without its error body")]
    UnexpectedStatus { action: &'static str, status: u16 },
    #[error("{action}: read Core's answer")]
    Decode {
        action: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("{action}: Core opened no session")]
    NoSession { action: &'static str },
    #[error("{action}: the request stopped before Core answered")]
    Stopped {
        action: &'static str,
        #[source]
        source: tokio::task::JoinError,
    },
    #[error("{action}: sign the request as this machine")]
    Proof {
        action: &'static str,
        #[source]
        source: crate::ProofHeadersError,
    },
    #[error("{action}: Core refused the call: {code} (request {request_id})")]
    Core {
        action: &'static str,
        status: u16,
        code: String,
        message: String,
        request_id: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    BadRequest,
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    Gone,
    PayloadTooLarge,
    RateLimited,
    QuotaExceeded,
    Unavailable,
    Internal,
    Unknown,
}

impl Refusal {
    #[must_use]
    pub fn of(code: &str) -> Self {
        match code {
            "bad_request" => Self::BadRequest,
            "unauthorized" => Self::Unauthorized,
            "forbidden" => Self::Forbidden,
            "not_found" => Self::NotFound,
            "conflict" => Self::Conflict,
            "gone" => Self::Gone,
            "payload_too_large" => Self::PayloadTooLarge,
            "rate_limited" => Self::RateLimited,
            "quota_exceeded" => Self::QuotaExceeded,
            "unavailable" => Self::Unavailable,
            "internal" => Self::Internal,
            _ => Self::Unknown,
        }
    }
}

impl NetworkError {
    #[must_use]
    pub fn refusal(&self) -> Option<Refusal> {
        self.core_code().map(Refusal::of)
    }

    #[must_use]
    pub const fn no_connection(&self) -> bool {
        matches!(self, Self::Transport { .. })
    }

    #[must_use]
    pub const fn is_unreachable(&self) -> bool {
        !matches!(self, Self::Core { .. })
    }

    #[must_use]
    pub fn core_code(&self) -> Option<&str> {
        match self {
            Self::Core { code, .. } => Some(code),
            Self::Client(_)
            | Self::Transport { .. }
            | Self::UnexpectedStatus { .. }
            | Self::Decode { .. }
            | Self::NoSession { .. }
            | Self::Proof { .. }
            | Self::Stopped { .. } => None,
        }
    }

    #[must_use]
    pub const fn status(&self) -> Option<u16> {
        match self {
            Self::Core { status, .. } | Self::UnexpectedStatus { status, .. } => Some(*status),
            Self::Client(_)
            | Self::Transport { .. }
            | Self::Decode { .. }
            | Self::NoSession { .. }
            | Self::Proof { .. }
            | Self::Stopped { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
struct CoreErrorBody {
    error: CoreErrorDetail,
}

#[derive(Clone, Debug, Deserialize)]
struct CoreErrorDetail {
    code: String,
    message: String,
    request_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jwk {
    pub kty: String,
    pub crv: String,
    pub x: String,
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewRoute {
    #[default]
    Individual,
    Shared,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineEntry {
    #[cfg(target_arch = "wasm32")]
    #[serde(skip)]
    pub preview: PreviewRoute,
    pub id: String,
    pub label: String,
    pub public_key: Jwk,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ml_dsa_key: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub revoked_at: Option<String>,
    #[serde(default)]
    pub last_seen_at: Option<String>,
    #[serde(default)]
    pub endpoints: Vec<crate::endpoint::Endpoint>,
}

#[derive(Serialize)]
struct RelayTicketRequest {
    #[serde(rename = "machineId")]
    machine_id: String,
    #[serde(rename = "cnfPubX")]
    cnf_pub_x: String,
    #[serde(rename = "cnfMlDsaHash", skip_serializing_if = "Option::is_none")]
    cnf_ml_dsa_hash: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct RelayTicket {
    pub ticket: String,
}

impl std::fmt::Debug for RelayTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RelayTicket(redacted)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProfile {
    pub account_id: String,
    pub email: String,
    pub display_name: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    pub totp_enrolled: bool,
    #[serde(default)]
    pub machines: Vec<MachineEntry>,
    #[serde(default)]
    pub latest_config_version: Option<u64>,
    #[serde(default)]
    pub country: Option<CountryCode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CountryCode(String);

impl CountryCode {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0:?} is not an ISO 3166 alpha-2 country code")]
pub struct InvalidCountryCode(String);

impl TryFrom<String> for CountryCode {
    type Error = InvalidCountryCode;

    fn try_from(code: String) -> Result<Self, Self::Error> {
        let known =
            code.len() == 2 && code.bytes().all(|byte| byte.is_ascii_uppercase()) && code != "XX";
        if known {
            Ok(Self(code))
        } else {
            Err(InvalidCountryCode(code))
        }
    }
}

impl From<CountryCode> for String {
    fn from(code: CountryCode) -> Self {
        code.0
    }
}

#[derive(Deserialize)]
struct AccountDetails {
    username: Option<String>,
}

#[derive(Deserialize)]
struct SessionList {
    sessions: Vec<SessionSummary>,
}

#[derive(Deserialize)]
struct SessionSummary {
    is_current: bool,
    country_code: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimRequest {
    code: String,
}

#[derive(Clone, Debug)]
pub struct CoreSessionClient {
    http: reqwest::Client,
    base_url: String,
}

impl CoreSessionClient {
    pub fn new(base_url: &str) -> Result<Self, NetworkError> {
        let http = reqwest::Client::builder()
            .build()
            .map_err(NetworkError::Client)?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    async fn check(
        response: reqwest::Response,
        action: &'static str,
    ) -> Result<reqwest::Response, NetworkError> {
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let body = response
            .bytes()
            .await
            .map_err(|source| NetworkError::Decode { action, source })?;
        match serde_json::from_slice::<CoreErrorBody>(&body) {
            Ok(parsed) => Err(NetworkError::Core {
                action,
                status,
                code: parsed.error.code,
                message: parsed.error.message,
                request_id: parsed.error.request_id,
            }),
            Err(_not_core) => Err(NetworkError::UnexpectedStatus { action, status }),
        }
    }

    async fn send(
        request: reqwest::RequestBuilder,
        action: &'static str,
    ) -> Result<reqwest::Response, NetworkError> {
        let request = request.timeout(std::time::Duration::from_secs(30));
        let response = request
            .send()
            .await
            .map_err(|source| NetworkError::Transport { action, source })?;
        Self::check(response, action).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn authorize(
        request: reqwest::RequestBuilder,
        session: Option<&SessionToken>,
    ) -> reqwest::RequestBuilder {
        match session {
            Some(session) => request.bearer_auth(session.as_str()),
            None => request,
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn authorize(
        request: reqwest::RequestBuilder,
        _session: Option<&SessionToken>,
    ) -> reqwest::RequestBuilder {
        request.fetch_credentials_include()
    }

    async fn read<R: for<'de> Deserialize<'de>>(
        response: reqwest::Response,
        action: &'static str,
    ) -> Result<R, NetworkError> {
        response
            .json()
            .await
            .map_err(|source| NetworkError::Decode { action, source })
    }

    async fn post<B: Serialize + Sync, R: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: &B,
        session: Option<&SessionToken>,
        action: &'static str,
    ) -> Result<R, NetworkError> {
        let request = Self::authorize(self.http.post(self.url(path)).json(body), session);
        Self::read(Self::send(request, action).await?, action).await
    }

    async fn get<R: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        session: Option<&SessionToken>,
        action: &'static str,
    ) -> Result<R, NetworkError> {
        let request = Self::authorize(self.http.get(self.url(path)), session);
        Self::read(Self::send(request, action).await?, action).await
    }

    pub async fn magic_request(
        &self,
        email: &str,
        device_name: &str,
    ) -> Result<MagicRequestResponse, NetworkError> {
        self.post::<_, _>(
            "/v1/auth/magic/request",
            &MagicRequest {
                email: email.to_owned(),
                display_name: None,
                device_name: Some(device_name.to_owned()),
            },
            None,
            "request a sign-in link",
        )
        .await
    }

    pub async fn magic_status(
        &self,
        request_id: &str,
        request_secret: &str,
    ) -> Result<MagicStatusResponse, NetworkError> {
        self.post::<_, _>(
            "/v1/auth/magic/status",
            &MagicStatusRequest {
                request_id: request_id.to_owned(),
                request_secret: request_secret.to_owned(),
            },
            None,
            "check the sign-in request",
        )
        .await
    }

    pub async fn magic_finalize(
        &self,
        request_id: &str,
        request_secret: &str,
        proof: FinalizeProof,
    ) -> Result<(MagicFinalizeResponse, SessionToken), NetworkError> {
        let action = "finish signing in";
        let request =
            self.http
                .post(self.url("/v1/auth/magic/finalize"))
                .json(&MagicFinalizeRequest::new(
                    request_id.to_owned(),
                    request_secret.to_owned(),
                    proof,
                ));
        Self::opened_session(
            Self::send(Self::authorize(request, None), action).await?,
            action,
        )
        .await
    }

    pub async fn phone_sign_in(
        &self,
        request_id: &str,
        request_secret: &str,
    ) -> Result<PhoneSignInResponse, NetworkError> {
        self.post(
            "/v1/auth/phone",
            &PhoneSignInRequest {
                id: request_id.to_owned(),
                secret: request_secret.to_owned(),
            },
            None,
            "check the phone approval",
        )
        .await
    }

    pub async fn desktop_redeem(
        &self,
        code: &str,
        verifier: &str,
    ) -> Result<(MagicFinalizeResponse, SessionToken), NetworkError> {
        let action = "redeem the desktop sign-in";
        let request =
            self.http
                .post(self.url("/v1/auth/desktop/redeem"))
                .json(&DesktopRedeemRequest {
                    code: code.to_owned(),
                    verifier: verifier.to_owned(),
                });
        Self::opened_session(
            Self::send(Self::authorize(request, None), action).await?,
            action,
        )
        .await
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn remote_redeem(&self, verifier: &str) -> Result<RemoteRedeemed, NetworkError> {
        let action = "collect the approved sign-in";
        let request =
            self.http
                .post(self.url("/v1/auth/remote/redeem"))
                .json(&RemoteRedeemRequest {
                    verifier: verifier.to_owned(),
                });
        let response = Self::send(Self::authorize(request, None), action).await?;
        let session = Self::session_cookie(&response);
        match Self::read(response, action).await? {
            RemoteRedeemResponse::Pending => Ok(RemoteRedeemed::Pending),
            RemoteRedeemResponse::SignedIn => session
                .map(RemoteRedeemed::SignedIn)
                .ok_or(NetworkError::NoSession { action }),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn session_cookie(response: &reqwest::Response) -> Option<SessionToken> {
        response
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|cookie| {
                cookie
                    .split(';')
                    .next()
                    .and_then(|pair| pair.trim().strip_prefix("ast_session="))
                    .map(|token| SessionToken::new(token.to_owned()))
            })
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn opened_session(
        response: reqwest::Response,
        action: &'static str,
    ) -> Result<(MagicFinalizeResponse, SessionToken), NetworkError> {
        let token = Self::session_cookie(&response).ok_or(NetworkError::NoSession { action })?;
        let finalized: MagicFinalizeResponse = Self::read(response, action).await?;
        Ok((finalized, token))
    }

    #[cfg(target_arch = "wasm32")]
    async fn opened_session(
        response: reqwest::Response,
        action: &'static str,
    ) -> Result<(MagicFinalizeResponse, SessionToken), NetworkError> {
        let finalized = Self::read(response, action).await?;
        Ok((finalized, SessionToken::browser_cookie()))
    }

    pub async fn relay_quota(&self, session: &SessionToken) -> Result<RelayQuota, NetworkError> {
        self.get("/v1/relay/quota", Some(session), "load the Relay quota")
            .await
    }

    pub async fn me(&self, session: &SessionToken) -> Result<AccountProfile, NetworkError> {
        let action = "load the account";
        let request = Self::authorize(self.http.get(self.url("/v1/me")), Some(session));
        let response = Self::send(request, action).await?;
        #[cfg(target_arch = "wasm32")]
        let headers = response.headers().clone();
        let mut profile: AccountProfile = Self::read(response, action).await?;
        #[cfg(target_arch = "wasm32")]
        if headers
            .get("x-artisan-fleet")
            .is_some_and(|version| version == "1")
        {
            let local = headers.get("x-artisan-local-machine");
            for machine in &mut profile.machines {
                if local.is_none_or(|id| id.as_bytes() != machine.id.as_bytes()) {
                    machine.preview = PreviewRoute::Shared;
                }
            }
        }
        match self
            .get::<AccountDetails>("/v1/account/profile", Some(session), "load the profile")
            .await
        {
            Ok(details) => profile.username = details.username,
            Err(error) => tracing::warn!(%error, "load the profile; the account shows no username"),
        }
        match self.session_country(session).await {
            Ok(country) => profile.country = country,
            Err(error) => tracing::warn!(
                %error,
                "load the session location; speech language falls back to local signals"
            ),
        }
        Ok(profile)
    }

    async fn session_country(
        &self,
        session: &SessionToken,
    ) -> Result<Option<CountryCode>, NetworkError> {
        let list: SessionList = self
            .get("/v1/sessions", Some(session), "load the session location")
            .await?;
        let code = list
            .sessions
            .into_iter()
            .find(|summary| summary.is_current)
            .and_then(|summary| summary.country_code);
        Ok(code.and_then(|code| match CountryCode::try_from(code) {
            Ok(country) => Some(country),
            Err(error) => {
                tracing::warn!(%error, "read the session country");
                None
            }
        }))
    }

    pub async fn revoke_current(&self, session: &SessionToken) -> Result<(), NetworkError> {
        self.post::<_, serde::de::IgnoredAny>(
            "/v1/sessions/current/revoke",
            &serde_json::json!({}),
            Some(session),
            "sign out",
        )
        .await?;
        Ok(())
    }

    pub async fn revoke_all_sessions(&self, session: &SessionToken) -> Result<(), NetworkError> {
        self.post::<_, serde::de::IgnoredAny>(
            "/v1/sessions/revoke-all",
            &serde_json::json!({}),
            Some(session),
            "sign out everywhere",
        )
        .await?;
        Ok(())
    }

    pub async fn claim_enrollment(
        &self,
        session: &SessionToken,
        code: &str,
    ) -> Result<ClaimedEnrollment, NetworkError> {
        self.post(
            "/v1/machines/enrollments/claim",
            &ClaimRequest {
                code: code.to_owned(),
            },
            Some(session),
            "claim the pairing code",
        )
        .await
    }

    pub async fn machines(
        &self,
        session: &SessionToken,
    ) -> Result<Vec<MachineEntry>, NetworkError> {
        let list: MachineList = self
            .get("/v1/machines", Some(session), "list the account's machines")
            .await?;
        Ok(list.machines)
    }

    pub async fn revoke_machine(
        &self,
        session: &SessionToken,
        machine_id: &str,
    ) -> Result<(), NetworkError> {
        self.post::<_, serde::de::IgnoredAny>(
            &format!("/v1/machines/{machine_id}/revoke"),
            &serde_json::json!({}),
            Some(session),
            "remove the Forge",
        )
        .await?;
        Ok(())
    }

    pub async fn issue_relay_ticket(
        &self,
        session: &SessionToken,
        target_machine_id: &str,
        key: &crate::TicketKey,
    ) -> Result<RelayTicket, NetworkError> {
        self.post(
            "/v1/relay/ticket",
            &RelayTicketRequest {
                machine_id: target_machine_id.to_owned(),
                cnf_pub_x: key.ed25519_x.clone(),
                cnf_ml_dsa_hash: key.ml_dsa_hash.clone(),
            },
            Some(session),
            "issue the Relay admission ticket",
        )
        .await
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaimedEnrollment {
    enrollment_id: String,
}

#[derive(Clone, Copy, Debug)]
pub struct EnrolledKeys<'a> {
    pub ed25519_x: &'a str,
    pub ml_dsa: Option<&'a str>,
}

impl EnrolledKeys<'_> {
    #[must_use]
    pub const fn attestation(&self) -> crate::Attestation {
        match self.ml_dsa {
            Some(_) => crate::Attestation::WithMlDsa,
            None => crate::Attestation::Ed25519,
        }
    }
}

impl MachineEntry {
    #[must_use]
    pub fn enrolled_keys(&self) -> EnrolledKeys<'_> {
        EnrolledKeys {
            ed25519_x: &self.public_key.x,
            ml_dsa: self.ml_dsa_key.as_deref(),
        }
    }
}

impl ReachableMachine {
    #[must_use]
    pub fn enrolled_keys(&self) -> EnrolledKeys<'_> {
        EnrolledKeys {
            ed25519_x: &self.key_x,
            ml_dsa: self.ml_dsa_key.as_deref(),
        }
    }
}

pub struct MachineCredential {
    account_id: String,
    machine_id: String,
    secret: zeroize::Zeroizing<[u8; 32]>,
}

impl MachineCredential {
    #[must_use]
    pub fn new(account_id: String, machine_id: String, secret: [u8; 32]) -> Self {
        Self {
            account_id,
            machine_id,
            secret: zeroize::Zeroizing::new(secret),
        }
    }
}

impl std::fmt::Debug for MachineCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachineCredential")
            .field("account_id", &self.account_id)
            .field("machine_id", &self.machine_id)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReachableMachine {
    pub id: String,
    pub label: String,
    pub key_x: String,
    pub ml_dsa_key: Option<String>,
}

#[derive(Deserialize)]
struct MachineList {
    machines: Vec<MachineEntry>,
}

#[derive(Clone, Debug)]
pub struct CoreMachineClient {
    core: CoreSessionClient,
    credential: std::sync::Arc<MachineCredential>,
}

impl CoreMachineClient {
    pub fn new(base_url: &str, credential: MachineCredential) -> Result<Self, NetworkError> {
        Ok(Self {
            core: CoreSessionClient::new(base_url)?,
            credential: std::sync::Arc::new(credential),
        })
    }

    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.credential.account_id
    }

    #[must_use]
    pub fn machine_id(&self) -> &str {
        &self.credential.machine_id
    }

    fn signed(
        &self,
        request: reqwest::RequestBuilder,
        method: &str,
        path: &str,
        body: &[u8],
        action: &'static str,
    ) -> Result<reqwest::RequestBuilder, NetworkError> {
        let now = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            });
        let headers = crate::machine_proof_headers(
            &self.credential.machine_id,
            &self.credential.secret,
            method,
            path,
            body,
            now,
        )
        .map_err(|source| NetworkError::Proof { action, source })?;
        Ok(request.headers(headers))
    }

    pub async fn reachable_machines(&self) -> Result<Vec<ReachableMachine>, NetworkError> {
        let action = "list the account's machines";
        let path = "/v1/machines";
        let request = self.signed(
            self.core.http.get(self.core.url(path)),
            "GET",
            path,
            b"",
            action,
        )?;
        let list: MachineList =
            CoreSessionClient::read(CoreSessionClient::send(request, action).await?, action)
                .await?;
        Ok(list
            .machines
            .into_iter()
            .filter(|machine| machine.revoked_at.is_none())
            .map(|machine| ReachableMachine {
                id: machine.id,
                label: machine.label,
                key_x: machine.public_key.x,
                ml_dsa_key: machine.ml_dsa_key,
            })
            .collect())
    }

    pub async fn leave_account(&self) -> Result<(), NetworkError> {
        let action = "take this machine off its account";
        let path = "/v1/machines/self/revoke";
        let request = self.signed(
            self.core.http.post(self.core.url(path)),
            "POST",
            path,
            b"",
            action,
        )?;
        CoreSessionClient::read::<serde::de::IgnoredAny>(
            CoreSessionClient::send(request, action).await?,
            action,
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn dial_ticket(
        &self,
        target_machine_id: &str,
        key: &crate::TicketKey,
    ) -> Result<RelayTicket, NetworkError> {
        let action = "issue a Relay ticket to reach another machine";
        let path = "/v1/relay/ticket";
        let body = serde_json::to_vec(&RelayTicketRequest {
            machine_id: target_machine_id.to_owned(),
            cnf_pub_x: key.ed25519_x.clone(),
            cnf_ml_dsa_hash: key.ml_dsa_hash.clone(),
        })
        .expect("invariant: a relay ticket request always encodes as JSON");
        let request = self.signed(
            self.core
                .http
                .post(self.core.url(path))
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.clone()),
            "POST",
            path,
            &body,
            action,
        )?;
        CoreSessionClient::read(CoreSessionClient::send(request, action).await?, action).await
    }
}
