use artisan_account::{
    enrollment_confirm_body, enrollment_request_body, machine_proof_headers, sign_enrollment_proof,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_CORE_BASE_URL: &str = "https://api.artisan.st";

#[must_use]
pub fn core_base_url(explicit: Option<&str>) -> String {
    explicit
        .map(str::to_owned)
        .or_else(|| std::env::var("AST_CORE_BASE_URL").ok())
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_CORE_BASE_URL.to_owned())
}

pub(crate) fn now_sec() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
    )
    .unwrap_or(0)
}

#[derive(Debug, thiserror::Error)]
#[error("build the Core HTTP client")]
pub struct BuildCoreClientError(#[source] reqwest::Error);

pub use artisan_account::ProofHeadersError;

#[derive(Debug, thiserror::Error)]
pub enum CoreCallError {
    #[error("sign the Core {call} request")]
    Proof {
        call: &'static str,
        #[source]
        source: ProofHeadersError,
    },
    #[error("encode the Core {call} request")]
    Encode {
        call: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("reach Core for {call}")]
    Reach {
        call: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("Core answered {call} with {status}")]
    Refused {
        call: &'static str,
        status: reqwest::StatusCode,
    },
    #[error("read Core's answer to {call}")]
    Decode {
        call: &'static str,
        #[source]
        source: reqwest::Error,
    },
}

#[must_use]
pub(crate) fn protects_secrets(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|parsed| {
        parsed.username().is_empty()
            && parsed.password().is_none()
            && (parsed.scheme() == "https"
                || (parsed.scheme() == "http"
                    && matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))))
    })
}

#[derive(Clone, Debug)]
pub struct CoreClient {
    http: reqwest::Client,
    base_url: String,
}

#[derive(Clone, Copy)]
pub(crate) enum PeerAdmission {
    Hosted,
    Direct(artisan_account::DirectTicketHash),
}

impl CoreClient {
    pub fn new(base_url: &str) -> Result<Self, BuildCoreClientError> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(BuildCoreClientError)?,
            base_url: base_url.trim_end_matches('/').to_owned(),
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    async fn answer<T: serde::de::DeserializeOwned>(
        call: &'static str,
        response: Result<reqwest::Response, reqwest::Error>,
    ) -> Result<T, CoreCallError> {
        let response = response.map_err(|source| CoreCallError::Reach { call, source })?;
        let status = response.status();
        if !status.is_success() {
            return Err(CoreCallError::Refused { call, status });
        }
        response
            .json()
            .await
            .map_err(|source| CoreCallError::Decode { call, source })
    }

    pub async fn enroll_start(
        &self,
        public: &[u8; 32],
        label: &str,
        secret: &[u8; 32],
    ) -> Result<EnrollmentCreated, CoreCallError> {
        let now = now_sec();
        let public_b64u = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(public);
        let body_text = enrollment_request_body(&public_b64u, label, now);
        let proof = sign_enrollment_proof(secret, &body_text);
        let request = serde_json::json!({
            "publicKey": {"kty": "OKP", "crv": "Ed25519", "x": public_b64u},
            "label": label,
            "timestamp": now,
            "proof": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(proof),
        });
        let response = self
            .http
            .post(self.url("/v1/machines/enrollments"))
            .json(&request)
            .send()
            .await;
        Self::answer("enrollment start", response).await
    }

    pub async fn enrollment_status(
        &self,
        enrollment_id: &str,
        secret: &[u8; 32],
    ) -> Result<artisan_account::PairStatus, CoreCallError> {
        let call = "enrollment status";
        let now = now_sec();
        let path = format!("/v1/machines/enrollments/{enrollment_id}/status");
        let headers = machine_proof_headers(enrollment_id, secret, "GET", &path, b"", now)
            .map_err(|source| CoreCallError::Proof { call, source })?;
        let response = self.http.get(self.url(&path)).headers(headers).send().await;
        Self::answer(call, response).await
    }

    pub async fn confirm_enrollment(
        &self,
        enrollment_id: &str,
        account_id: &str,
        public: &[u8; 32],
        secret: &[u8; 32],
    ) -> Result<ConfirmedMachine, CoreCallError> {
        let call = "enrollment confirm";
        let public_b64u = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(public);
        let body_text = enrollment_confirm_body(enrollment_id, account_id, &public_b64u);
        let confirmation = sign_enrollment_proof(secret, &body_text);
        let request = serde_json::json!({
            "enrollmentId": enrollment_id,
            "accountId": account_id,
            "confirmation": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(confirmation),
        });
        let path = "/v1/machines/enrollments/confirm";
        let body = serde_json::to_vec(&request)
            .map_err(|source| CoreCallError::Encode { call, source })?;
        let headers = machine_proof_headers(enrollment_id, secret, "POST", path, &body, now_sec())
            .map_err(|source| CoreCallError::Proof { call, source })?;
        let response = self
            .http
            .post(self.url(path))
            .headers(headers)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await;
        Self::answer(call, response).await
    }

    pub(crate) async fn issue_relay_ticket(
        &self,
        machine_id: &str,
        secret: &[u8; 32],
    ) -> Result<RelayTicket, CoreCallError> {
        self.machine_post(
            "relay ticket",
            "/v1/relay/ticket",
            machine_id,
            secret,
            &serde_json::json!({}),
        )
        .await
    }

    pub(crate) async fn verify_relay_peer(
        &self,
        machine_id: &str,
        secret: &[u8; 32],
        client_key: &[u8; 32],
        client_ml_dsa_hash: Option<&str>,
        admission: PeerAdmission,
    ) -> Result<RelayPeer, CoreCallError> {
        let client_key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(client_key);
        let request = match admission {
            PeerAdmission::Hosted => PeerRequest {
                client_key,
                client_ml_dsa_hash,
                direct_ticket_hash: None,
            },
            PeerAdmission::Direct(ticket) => PeerRequest {
                client_key,
                client_ml_dsa_hash,
                direct_ticket_hash: Some(ticket.to_hex()),
            },
        };
        self.machine_post("relay peer", "/v1/relay/peer", machine_id, secret, &request)
            .await
    }

    pub(crate) async fn confirm_connection(
        &self,
        machine_id: &str,
        secret: &[u8; 32],
        connection: &str,
    ) -> Result<ConfirmedConnection, CoreCallError> {
        self.machine_post(
            "connected app",
            "/v1/connections/confirm",
            machine_id,
            secret,
            &serde_json::json!({ "connection": connection }),
        )
        .await
    }

    pub(crate) async fn register_ml_dsa_key(
        &self,
        machine_id: &str,
        secret: &[u8; 32],
    ) -> Result<(), CoreCallError> {
        self.machine_post::<serde::de::IgnoredAny>(
            "ML-DSA-65 key registration",
            "/v1/machines/self/ml-dsa-key",
            machine_id,
            secret,
            &artisan_account::MlDsaRegistration::new(machine_id, secret),
        )
        .await
        .map(|_| ())
    }

    pub(crate) async fn publish_endpoints(
        &self,
        machine_id: &str,
        secret: &[u8; 32],
        endpoints: &[crate::endpoints::Endpoint],
    ) -> Result<(), CoreCallError> {
        self.machine_post::<serde::de::IgnoredAny>(
            "machine endpoints",
            "/v1/machines/self/endpoints",
            machine_id,
            secret,
            &serde_json::json!({ "endpoints": endpoints }),
        )
        .await
        .map(|_| ())
    }

    pub(crate) async fn machine_post<T: serde::de::DeserializeOwned>(
        &self,
        call: &'static str,
        path: &str,
        machine_id: &str,
        secret: &[u8; 32],
        request: &(impl Serialize + Sync),
    ) -> Result<T, CoreCallError> {
        let body =
            serde_json::to_vec(request).map_err(|source| CoreCallError::Encode { call, source })?;
        let headers = machine_proof_headers(machine_id, secret, "POST", path, &body, now_sec())
            .map_err(|source| CoreCallError::Proof { call, source })?;
        let response = self
            .http
            .post(self.url(path))
            .headers(headers)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await;
        Self::answer(call, response).await
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentCreated {
    pub enrollment_id: String,
    pub code: String,
    pub expires_at: String,
    pub key_fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmedMachine {
    pub machine_id: String,
    pub account_id: String,
}

#[derive(Serialize)]
struct PeerRequest<'a> {
    #[serde(rename = "cnfPubX")]
    client_key: String,
    #[serde(rename = "cnfMlDsaHash", skip_serializing_if = "Option::is_none")]
    client_ml_dsa_hash: Option<&'a str>,
    #[serde(rename = "directTicketHash", skip_serializing_if = "Option::is_none")]
    direct_ticket_hash: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RelayTicket {
    pub(crate) ticket: String,
}

impl std::fmt::Debug for RelayTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RelayTicket(redacted)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteDesktop {
    Included,
    Excluded,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ConfirmedConnection {
    pub(crate) id: String,
    pub(crate) account_id: String,
    pub(crate) name: String,
}

#[derive(Debug, Deserialize)]
#[serde(from = "RelayPeerReply")]
pub(crate) struct RelayPeer {
    pub(crate) account_id: String,
    pub(crate) remote_desktop: RemoteDesktop,
}

#[derive(Deserialize)]
struct RelayPeerReply {
    account_id: String,
    #[serde(default)]
    plus: bool,
    #[serde(default)]
    capabilities: CapabilitiesReply,
}

#[derive(Default, Deserialize)]
struct CapabilitiesReply {
    remote_desktop: Option<bool>,
}

impl From<RelayPeerReply> for RelayPeer {
    fn from(reply: RelayPeerReply) -> Self {
        let remote_desktop = if reply.capabilities.remote_desktop.unwrap_or(reply.plus) {
            RemoteDesktop::Included
        } else {
            RemoteDesktop::Excluded
        };
        Self {
            account_id: reply.account_id,
            remote_desktop,
        }
    }
}

#[cfg(test)]
#[path = "../tests/core/unit.rs"]
mod tests;
