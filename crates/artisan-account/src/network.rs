use serde::{Deserialize, Serialize};

use crate::signin::{
    DesktopRedeemRequest, MagicFinalizeRequest, MagicFinalizeResponse, MagicRequest,
    MagicRequestResponse, MagicStatusRequest, MagicStatusResponse,
};

#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(artisan_api::Secret);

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
        code: String,
        message: String,
        request_id: String,
    },
}

impl NetworkError {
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineEntry {
    pub id: String,
    pub label: String,
    pub public_key: Jwk,
    pub created_at: String,
    #[serde(default)]
    pub revoked_at: Option<String>,
    #[serde(default)]
    pub last_seen_at: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanTier {
    Free,
    Go,
    Pro,
    Ultra,
}

impl PlanTier {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Go => "Go",
            Self::Pro => "Pro",
            Self::Ultra => "Ultra",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct RelayQuota {
    pub plan: PlanTier,
    pub period: String,
    pub bytes_used: u64,
    pub bytes_limit: u64,
}

impl RelayQuota {
    #[must_use]
    pub fn used_percent(&self) -> u64 {
        self.bytes_used
            .saturating_mul(100)
            .checked_div(self.bytes_limit)
            .map_or(100, |percent| percent.min(100))
    }
}

#[derive(Serialize)]
struct RelayTicketRequest {
    #[serde(rename = "machineId")]
    machine_id: String,
    #[serde(rename = "cnfPubX")]
    cnf_pub_x: String,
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
}

#[derive(Deserialize)]
struct AccountDetails {
    username: Option<String>,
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
            .timeout(std::time::Duration::from_secs(30))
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
        let response = request
            .send()
            .await
            .map_err(|source| NetworkError::Transport { action, source })?;
        Self::check(response, action).await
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
        let mut request = self.http.post(self.url(path)).json(body);
        if let Some(session) = session {
            request = request.bearer_auth(session.as_str());
        }
        Self::read(Self::send(request, action).await?, action).await
    }

    async fn get<R: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        session: Option<&SessionToken>,
        action: &'static str,
    ) -> Result<R, NetworkError> {
        let mut request = self.http.get(self.url(path));
        if let Some(session) = session {
            request = request.bearer_auth(session.as_str());
        }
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
        totp_code: Option<&str>,
        recovery_code: Option<&str>,
    ) -> Result<(MagicFinalizeResponse, SessionToken), NetworkError> {
        let action = "finish signing in";
        let request =
            self.http
                .post(self.url("/v1/auth/magic/finalize"))
                .json(&MagicFinalizeRequest {
                    request_id: request_id.to_owned(),
                    request_secret: request_secret.to_owned(),
                    totp_code: totp_code.map(str::to_owned),
                    recovery_code: recovery_code.map(str::to_owned),
                });
        Self::opened_session(Self::send(request, action).await?, action).await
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
        Self::opened_session(Self::send(request, action).await?, action).await
    }

    async fn opened_session(
        response: reqwest::Response,
        action: &'static str,
    ) -> Result<(MagicFinalizeResponse, SessionToken), NetworkError> {
        let token = response
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|cookie| {
                cookie
                    .split(';')
                    .next()
                    .and_then(|pair| pair.trim().strip_prefix("ast_session="))
                    .map(str::to_owned)
            })
            .ok_or(NetworkError::NoSession { action })?;
        let finalized: MagicFinalizeResponse = Self::read(response, action).await?;
        Ok((finalized, SessionToken::new(token)))
    }

    pub async fn relay_quota(&self, session: &SessionToken) -> Result<RelayQuota, NetworkError> {
        self.get("/v1/relay/quota", Some(session), "load the Relay quota")
            .await
    }

    pub async fn me(&self, session: &SessionToken) -> Result<AccountProfile, NetworkError> {
        let mut profile: AccountProfile = self
            .get("/v1/me", Some(session), "load the account")
            .await?;
        if let Ok(details) = self
            .get::<AccountDetails>("/v1/account/profile", Some(session), "load the profile")
            .await
        {
            profile.username = details.username;
        }
        Ok(profile)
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
        cnf_x_b64u: &str,
    ) -> Result<RelayTicket, NetworkError> {
        self.post(
            "/v1/relay/ticket",
            &RelayTicketRequest {
                machine_id: target_machine_id.to_owned(),
                cnf_pub_x: cnf_x_b64u.to_owned(),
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

pub struct MachineCredential {
    pub account_id: String,
    pub machine_id: String,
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
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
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
            })
            .collect())
    }

    pub async fn dial_ticket(
        &self,
        target_machine_id: &str,
        cnf_x_b64u: &str,
    ) -> Result<RelayTicket, NetworkError> {
        let action = "issue a Relay ticket to reach another machine";
        let path = "/v1/relay/ticket";
        let body = serde_json::to_vec(&RelayTicketRequest {
            machine_id: target_machine_id.to_owned(),
            cnf_pub_x: cnf_x_b64u.to_owned(),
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
