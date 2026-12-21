use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MagicRequest {
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "deviceName")]
    pub device_name: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MagicRequestResponse {
    pub request_id: String,
    pub request_secret: String,
    pub expires_at: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MagicStatusRequest {
    #[serde(rename = "requestId")]
    pub request_id: String,
    #[serde(rename = "requestSecret")]
    pub request_secret: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MagicStatus {
    Pending,
    EmailApproved,
    Completed,
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecondStep {
    None,
    Authenticator,
    Phone,
}

#[derive(Deserialize)]
struct WireMagicStatus {
    request_id: String,
    status: MagicStatus,
    totp_required: bool,
    #[serde(default)]
    phone: bool,
    email: String,
    expires_at: String,
}

impl From<WireMagicStatus> for MagicStatusResponse {
    fn from(wire: WireMagicStatus) -> Self {
        let second_step = match (wire.totp_required, wire.phone) {
            (false, _) => SecondStep::None,
            (true, false) => SecondStep::Authenticator,
            (true, true) => SecondStep::Phone,
        };
        Self {
            request_id: wire.request_id,
            status: wire.status,
            second_step,
            email: wire.email,
            expires_at: wire.expires_at,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(from = "WireMagicStatus")]
pub struct MagicStatusResponse {
    pub request_id: String,
    pub status: MagicStatus,
    pub second_step: SecondStep,
    pub email: String,
    pub expires_at: String,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(crate) struct PhoneSignInRequest {
    pub id: String,
    pub secret: String,
}

impl std::fmt::Debug for PhoneSignInRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhoneSignInRequest")
            .field("id", &self.id)
            .field("secret", &"redacted")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneApprovalState {
    Pending,
    Declined,
    Approved,
    Expired,
    Consumed,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PhoneApproval {
    pub id: String,
    pub state: PhoneApprovalState,
    pub label: String,
    #[serde(rename = "totp_enabled")]
    pub authenticator: bool,
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct PhoneSignInResponse {
    pub active: Option<PhoneApproval>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum FinalizeProof {
    None,
    Authenticator(String),
    Recovery(String),
    Phone(String),
}

impl std::fmt::Debug for FinalizeProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Authenticator(_) => "Authenticator(redacted)",
            Self::Recovery(_) => "Recovery(redacted)",
            Self::Phone(_) => "Phone(redacted)",
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MagicFinalizeRequest {
    #[serde(rename = "requestId")]
    pub request_id: String,
    #[serde(rename = "requestSecret")]
    pub request_secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "totpCode")]
    pub totp_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "recoveryCode")]
    pub recovery_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "phoneApproval")]
    pub phone_approval: Option<String>,
}

impl MagicFinalizeRequest {
    pub(crate) fn new(request_id: String, request_secret: String, proof: FinalizeProof) -> Self {
        let (totp_code, recovery_code, phone_approval) = match proof {
            FinalizeProof::None => (None, None, None),
            FinalizeProof::Authenticator(code) => (Some(code), None, None),
            FinalizeProof::Recovery(code) => (None, Some(code), None),
            FinalizeProof::Phone(approval) => (None, None, Some(approval)),
        };
        Self {
            request_id,
            request_secret,
            totp_code,
            recovery_code,
            phone_approval,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DesktopRedeemRequest {
    pub code: String,
    pub verifier: String,
}

impl std::fmt::Debug for MagicRequestResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MagicRequestResponse")
            .field("request_id", &self.request_id)
            .field("request_secret", &"redacted")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl std::fmt::Debug for MagicStatusRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MagicStatusRequest")
            .field("request_id", &self.request_id)
            .field("request_secret", &"redacted")
            .finish()
    }
}

impl std::fmt::Debug for MagicFinalizeRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MagicFinalizeRequest")
            .field("request_id", &self.request_id)
            .field("request_secret", &"redacted")
            .field(
                "totp_code",
                &self.totp_code.as_ref().map(|_code| "redacted"),
            )
            .field(
                "recovery_code",
                &self.recovery_code.as_ref().map(|_code| "redacted"),
            )
            .field(
                "phone_approval",
                &self.phone_approval.as_ref().map(|_approval| "redacted"),
            )
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RemoteRedeemRequest {
    pub verifier: String,
}

impl std::fmt::Debug for RemoteRedeemRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RemoteRedeemRequest(redacted)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub(crate) enum RemoteRedeemResponse {
    Pending,
    SignedIn,
}

impl std::fmt::Debug for DesktopRedeemRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DesktopRedeemRequest(redacted)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MagicFinalizeResponse {
    pub session_id: String,
    pub account_id: String,
    pub expires_at: String,
    pub totp_verified: bool,
}

#[cfg(test)]
#[path = "../tests/signin/unit.rs"]
mod tests;
