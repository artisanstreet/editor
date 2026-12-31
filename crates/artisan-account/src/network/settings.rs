use super::passkeys::{Passkey, PasskeyId};
use super::{CoreSessionClient, NetworkError, SessionToken};
use chrono::{DateTime, FixedOffset};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    Email,
    Google,
    Github,
}

impl Method {
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Google => "google",
            Self::Github => "github",
        }
    }
}

#[derive(Deserialize, Debug)]
struct Linked {
    kind: Method,
    created_at: DateTime<FixedOffset>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodState {
    Linked { since: DateTime<FixedOffset> },
    LinkProvider,
    EnableEmail,
    Retired,
}

#[derive(Deserialize, Debug)]
struct Methods {
    methods: Vec<Linked>,
    #[serde(default)]
    legacy_email: bool,
}

#[derive(Deserialize, Debug)]
struct Details {
    phone: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Deletion {
    None,
    Pending { purge_after: DateTime<FixedOffset> },
    Cancelled,
    Done,
}

#[derive(Deserialize)]
pub struct Enrollment {
    pub otpauth_url: String,
    pub recovery_codes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SessionId(String);

#[derive(Deserialize, Debug)]
pub struct Session {
    pub id: SessionId,
    #[serde(default)]
    pub is_current: bool,
    pub device_name: String,
    pub browser: Option<String>,
    pub device: Option<String>,
    pub country_code: Option<String>,
    pub last_seen_at: Option<DateTime<FixedOffset>>,
    pub created_at: DateTime<FixedOffset>,
    expires_at: DateTime<FixedOffset>,
    revoked_at: Option<DateTime<FixedOffset>>,
}

impl Session {
    #[must_use]
    pub fn label(&self) -> Option<String> {
        let named = |text: &str| {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let device = self
            .device
            .as_deref()
            .and_then(named)
            .or_else(|| named(&self.device_name));
        match (self.browser.as_deref().and_then(named), device) {
            (Some(browser), Some(device)) => Some(format!("{browser} on {device}")),
            (browser, device) => browser.or(device),
        }
    }
}

#[derive(Deserialize, Debug)]
pub struct Sessions {
    sessions: Vec<Session>,
}

impl Sessions {
    #[must_use]
    pub fn active(mut self, now: i64) -> Vec<Session> {
        self.sessions
            .retain(|s| s.revoked_at.is_none() && s.expires_at.timestamp() > now);
        self.sessions
            .sort_by_key(|s| (!s.is_current, std::cmp::Reverse(s.created_at)));
        self.sessions
    }
}

#[derive(Debug)]
pub struct Settings {
    pub phone: Option<String>,
    sign_in: Methods,
    pub passkeys: Option<Vec<Passkey>>,
    pub sessions: Vec<Session>,
    pub deletion: Deletion,
}

impl Settings {
    #[must_use]
    pub fn multiple_methods(&self) -> bool {
        let passkeys = self.passkeys.as_deref().map_or(0, <[Passkey]>::len);
        let methods = self
            .sign_in
            .methods
            .iter()
            .filter(|link| passkeys == 0 || link.kind != Method::Email)
            .count();
        methods + passkeys > 1
    }

    #[must_use]
    pub fn method(&self, method: Method) -> MethodState {
        let has_passkey = self.passkeys.as_ref().is_some_and(|keys| !keys.is_empty());
        match self.sign_in.methods.iter().find(|item| item.kind == method) {
            _ if method == Method::Email && has_passkey => MethodState::Retired,
            Some(link) => MethodState::Linked {
                since: link.created_at,
            },
            None if method != Method::Email => MethodState::LinkProvider,
            None if self.sign_in.legacy_email => MethodState::EnableEmail,
            None => MethodState::Retired,
        }
    }
}

pub enum Change {
    Reload,
    Name(String),
    Username(String),
    Phone(Option<String>),
    Avatar(String),
    EnableEmail,
    Unlink(Method, Option<String>),
    Enroll,
    Confirm(String),
    DisableTotp(String),
    Revoke(SessionId),
    RemovePasskey(PasskeyId, Option<String>),
    DisableAccount,
    Delete(Option<String>),
    CancelDeletion,
}

#[derive(Debug)]
pub enum Outcome {
    Loaded(Settings),
    Enrolling(Enrollment),
    Disabled,
    Saved,
}

impl CoreSessionClient {
    async fn settings(&self, session: &SessionToken) -> Result<Settings, NetworkError> {
        let auth = Some(session);
        let (details, methods, passkeys, sessions, deletion) = tokio::try_join!(
            self.get::<Details>("/v1/account/profile", auth, "load phone number"),
            self.get::<Methods>("/v1/account/sign-in-methods", auth, "load sign-in methods"),
            self.passkeys(session),
            self.get::<Sessions>("/v1/sessions", auth, "load active sessions"),
            self.get::<Deletion>("/v1/account/deletion", auth, "load deletion status"),
        )?;
        let now = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .expect("invariant: the current time follows the Unix epoch");
        Ok(Settings {
            phone: details.phone,
            sign_in: methods,
            passkeys,
            sessions: sessions.active(
                i64::try_from(now.as_secs()).expect("invariant: current Unix seconds fit in i64"),
            ),
            deletion,
        })
    }

    pub async fn account_change(
        &self,
        session: &SessionToken,
        change: Change,
    ) -> Result<Outcome, NetworkError> {
        use serde_json::json;
        let auth = Some(session);
        let factor = |code: Option<String>| {
            code.map_or_else(|| json!({}), |value| json!({"totpCode": value}))
        };
        let (path, body, operation) = match change {
            Change::Reload => return self.settings(session).await.map(Outcome::Loaded),
            Change::Enroll => {
                return self
                    .post(
                        "/v1/auth/totp/enroll",
                        &json!({}),
                        auth,
                        "set up two-step sign-in",
                    )
                    .await
                    .map(Outcome::Enrolling);
            }
            Change::RemovePasskey(id, code) => {
                return self
                    .remove_passkey(session, &id, code.as_deref())
                    .await
                    .map(|()| Outcome::Saved);
            }
            Change::Name(name) => (
                "account/profile/name".into(),
                json!({"displayName":name}),
                "save display name",
            ),
            Change::Username(name) => (
                "account/profile/username".into(),
                json!({"username":name}),
                "save username",
            ),
            Change::Phone(phone) => (
                "account/profile/phone".into(),
                json!({"phone":phone}),
                "save phone number",
            ),
            Change::Avatar(data) => (
                "account/profile/avatar".into(),
                json!({"avatar":data}),
                "save profile picture",
            ),
            Change::EnableEmail => (
                "account/sign-in-methods/email".into(),
                json!({}),
                "enable email sign-in",
            ),
            Change::Unlink(kind, code) => (
                format!("account/sign-in-methods/{}/remove", kind.slug()),
                factor(code),
                "unlink sign-in method",
            ),
            Change::Confirm(code) => (
                "auth/totp/verify".into(),
                json!({"code":code}),
                "verify authenticator",
            ),
            Change::DisableTotp(code) => (
                "auth/totp/disable".into(),
                json!({"code":code}),
                "turn off two-step sign-in",
            ),
            Change::Revoke(id) => (
                format!("sessions/{}/revoke", id.0),
                json!({}),
                "revoke session",
            ),
            Change::Delete(code) => (
                "account/deletion/request".into(),
                factor(code),
                "schedule account deletion",
            ),
            Change::CancelDeletion => (
                "account/deletion/cancel".into(),
                json!({}),
                "cancel account deletion",
            ),
            Change::DisableAccount => {
                self.post::<_, serde::de::IgnoredAny>(
                    "/v1/account/disable",
                    &json!({}),
                    auth,
                    "disable account",
                )
                .await?;
                return Ok(Outcome::Disabled);
            }
        };
        self.post::<_, serde::de::IgnoredAny>(&format!("/v1/{path}"), &body, auth, operation)
            .await?;
        Ok(Outcome::Saved)
    }
}

impl std::fmt::Debug for Enrollment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Enrollment(redacted)")
    }
}

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Change(redacted)")
    }
}
