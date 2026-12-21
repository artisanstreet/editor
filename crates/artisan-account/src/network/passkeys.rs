use super::{CoreSessionClient, NetworkError, SessionToken};
use crate::signin::MagicFinalizeResponse;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

#[derive(Clone, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&URL_SAFE_NO_PAD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        URL_SAFE_NO_PAD
            .decode(String::deserialize(deserializer)?)
            .map(Self)
            .map_err(D::Error::custom)
    }
}

impl std::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bytes({})", self.0.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasskeyId(String);

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Passkey {
    pub id: PasskeyId,
    pub name: String,
    pub created_at: DateTime<FixedOffset>,
    pub last_used_at: Option<DateTime<FixedOffset>>,
}

#[derive(Deserialize)]
struct Passkeys {
    passkeys: Vec<Passkey>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SignInChallenge {
    request_id: String,
    pub challenge: Bytes,
    pub rp_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assertion {
    pub id: Bytes,
    pub client_data_json: Bytes,
    pub authenticator_data: Bytes,
    pub signature: Bytes,
    pub user_handle: Bytes,
}

#[derive(Serialize)]
struct SignInAnswer<'a> {
    request_id: &'a str,
    credential: &'a Assertion,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PasskeyUser {
    pub id: Bytes,
    pub name: String,
    pub display_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CreationChallenge {
    request_id: String,
    pub challenge: Bytes,
    pub rp_id: String,
    pub user: PasskeyUser,
    pub exclude: Vec<Bytes>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub id: Bytes,
    pub client_data_json: Bytes,
    pub attestation_object: Bytes,
}

#[derive(Serialize)]
struct CreationAnswer<'a> {
    request_id: &'a str,
    name: &'a str,
    credential: &'a Registration,
}

#[derive(Serialize)]
struct Factor<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    totp_code: Option<&'a str>,
}

impl std::fmt::Debug for PasskeyUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PasskeyUser(redacted)")
    }
}

impl PasskeyId {
    pub(super) fn revoke_path(&self) -> String {
        format!("/v1/account/passkeys/{}/revoke", self.0)
    }
}

impl CoreSessionClient {
    pub async fn passkey_sign_in_challenge(&self) -> Result<SignInChallenge, NetworkError> {
        self.post(
            "/v1/auth/passkey/options",
            &serde_json::json!({}),
            None,
            "start a passkey sign-in",
        )
        .await
    }

    pub async fn passkey_sign_in(
        &self,
        challenge: &SignInChallenge,
        credential: &Assertion,
    ) -> Result<(MagicFinalizeResponse, SessionToken), NetworkError> {
        let action = "finish a passkey sign-in";
        let request = self
            .http
            .post(self.url("/v1/auth/passkey/finish"))
            .json(&SignInAnswer {
                request_id: &challenge.request_id,
                credential,
            });
        Self::opened_session(
            Self::send(Self::authorize(request, None), action).await?,
            action,
        )
        .await
    }

    pub async fn passkey_creation_challenge(
        &self,
        session: &SessionToken,
        totp_code: Option<&str>,
    ) -> Result<CreationChallenge, NetworkError> {
        self.post(
            "/v1/account/passkeys/options",
            &Factor { totp_code },
            Some(session),
            "start adding a passkey",
        )
        .await
    }

    pub async fn add_passkey(
        &self,
        session: &SessionToken,
        challenge: &CreationChallenge,
        name: &str,
        credential: &Registration,
    ) -> Result<(), NetworkError> {
        self.post::<_, serde::de::IgnoredAny>(
            "/v1/account/passkeys",
            &CreationAnswer {
                request_id: &challenge.request_id,
                name,
                credential,
            },
            Some(session),
            "add a passkey",
        )
        .await?;
        Ok(())
    }

    pub(super) async fn remove_passkey(
        &self,
        session: &SessionToken,
        passkey: &PasskeyId,
        totp_code: Option<&str>,
    ) -> Result<(), NetworkError> {
        self.post::<_, serde::de::IgnoredAny>(
            &passkey.revoke_path(),
            &Factor { totp_code },
            Some(session),
            "remove a passkey",
        )
        .await?;
        Ok(())
    }

    pub(super) async fn passkeys(
        &self,
        session: &SessionToken,
    ) -> Result<Option<Vec<Passkey>>, NetworkError> {
        match self
            .get::<Passkeys>("/v1/account/passkeys", Some(session), "load passkeys")
            .await
        {
            Ok(list) => Ok(Some(list.passkeys)),
            Err(NetworkError::UnexpectedStatus { status: 404, .. }) => Ok(None),
            Err(error) if error.core_code() == Some("not_found") => Ok(None),
            Err(error) => Err(error),
        }
    }
}
