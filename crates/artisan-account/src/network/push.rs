use super::{CoreMachineClient, CoreSessionClient, NetworkError, SessionToken};
use artisan_api::ThreadId;
use serde::{Deserialize, Serialize};

const ENDPOINT: &str = "/v1/editor/push";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Providers {
    pub apple: bool,
    pub web_key: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Environment {
    Sandbox,
    Production,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "_tag")]
pub enum Registration {
    Disable,
    Apple {
        token: String,
        environment: Environment,
    },
    Web {
        endpoint: String,
        auth: String,
        p256dh: String,
    },
}

impl Registration {
    #[must_use]
    pub fn apple(token: &[u8], environment: Environment) -> Self {
        Self::Apple {
            token: hex::encode(token),
            environment,
        }
    }
}

impl std::fmt::Debug for Registration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Disable => "Disable",
            Self::Apple { .. } => "Apple(redacted)",
            Self::Web { .. } => "Web(redacted)",
        })
    }
}

impl CoreSessionClient {
    pub async fn push_providers(&self, session: &SessionToken) -> Result<Providers, NetworkError> {
        self.get(ENDPOINT, Some(session), "discover notification providers")
            .await
    }

    pub async fn register_push(
        &self,
        session: &SessionToken,
        device: &Registration,
    ) -> Result<(), NetworkError> {
        self.post::<_, serde::de::IgnoredAny>(
            ENDPOINT,
            device,
            Some(session),
            "update this device's notifications",
        )
        .await?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum Kind {
    Question,
    Finished,
    Failed,
    Interrupted,
    Refused,
}

#[derive(Serialize)]
struct Alert<'a> {
    thread: &'a ThreadId,
    kind: Kind,
}

#[derive(Deserialize)]
struct Recipients {
    enabled: bool,
}

impl CoreMachineClient {
    async fn push_request<R: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: Vec<u8>,
        action: &'static str,
    ) -> Result<R, NetworkError> {
        let request = self.signed(
            self.core
                .http
                .post(self.core.url(path))
                .header(reqwest::header::CONTENT_TYPE, "application/json"),
            "POST",
            path,
            &body,
            action,
        )?;
        CoreSessionClient::read(
            CoreSessionClient::send(request.body(body), action).await?,
            action,
        )
        .await
    }

    pub async fn push_enabled(&self) -> Result<bool, NetworkError> {
        let status: Recipients = self
            .push_request(
                "/v1/editor/push/status",
                b"{}".to_vec(),
                "check for devices receiving notifications",
            )
            .await?;
        Ok(status.enabled)
    }

    pub async fn notify(&self, thread: &ThreadId, kind: Kind) -> Result<(), NetworkError> {
        let body = serde_json::to_vec(&Alert { thread, kind })
            .expect("invariant: a thread identifier and notification kind encode as JSON");
        self.push_request::<serde::de::IgnoredAny>(
            "/v1/editor/push/notify",
            body,
            "notify this account's devices",
        )
        .await?;
        Ok(())
    }
}
