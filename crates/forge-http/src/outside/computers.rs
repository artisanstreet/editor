use super::OutsideError;
use artisan_account::ReachableMachine;
use artisan_api::{ThreadId, TunnelRequest};
use forge_runs::Refused;
use serde::de::DeserializeOwned;
use serde_json::Value;

const THREAD_LINK: &str = "artisan://thread/";

#[derive(Clone, Debug)]
pub(super) struct Computer {
    pub(super) machine: ReachableMachine,
    pub(super) here: bool,
}

impl Computer {
    pub(super) fn link(&self, thread: &ThreadId) -> String {
        format!("{THREAD_LINK}{}/{thread}", self.machine.id)
    }

    fn is(&self, name: &str) -> bool {
        self.machine.id == name || self.machine.label.eq_ignore_ascii_case(name)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ThreadLink {
    pub(super) machine: String,
    pub(super) thread: ThreadId,
}

impl ThreadLink {
    pub(super) fn parse(link: &str) -> Result<Self, Refused> {
        link.trim()
            .strip_prefix(THREAD_LINK)
            .and_then(|rest| rest.trim_end_matches('/').split_once('/'))
            .filter(|(machine, thread)| {
                !machine.is_empty() && !thread.is_empty() && plain(thread)
            })
            .map(|(machine, thread)| Self {
                machine: machine.to_owned(),
                thread: ThreadId::from(thread),
            })
            .ok_or_else(|| {
                Refused(format!(
                    "{link} isn't a thread link; use the artisan://thread/... value another tool returned."
                ))
            })
    }
}

fn plain(id: &str) -> bool {
    id.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
}

pub(super) struct Computers {
    pub(super) app: crate::routes::App,
    pub(super) account: String,
}

impl Computers {
    pub(super) async fn all(&self) -> Result<Vec<Computer>, OutsideError> {
        Ok(self
            .app
            .machines
            .list()
            .await?
            .into_iter()
            .map(|(machine, here)| Computer { machine, here })
            .collect())
    }

    pub(super) async fn named(&self, name: &str) -> Result<Computer, OutsideError> {
        self.all()
            .await?
            .into_iter()
            .find(|computer| computer.is(name.trim()))
            .ok_or_else(|| {
                Refused(format!(
                    "No computer on this account is called {name}; list_hosts shows them."
                ))
                .into()
            })
    }

    pub(super) async fn one(&self, name: Option<&str>) -> Result<Computer, OutsideError> {
        if let Some(name) = name {
            return self.named(name).await;
        }
        let mut all = self.all().await?;
        if all.len() == 1 {
            return Ok(all.remove(0));
        }
        Err(Refused(
            "This account has several computers; name one with `host`. list_hosts shows them."
                .to_owned(),
        )
        .into())
    }

    pub(super) async fn here(&self) -> Result<Computer, OutsideError> {
        self.all()
            .await?
            .into_iter()
            .find(|computer| computer.here)
            .ok_or_else(|| {
                Refused("This computer is no longer on its Artisan account.".to_owned()).into()
            })
    }

    async fn local(
        &self,
        method: &'static str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, OutsideError> {
        let router = crate::routes::router(self.app.clone()).layer(axum::Extension(
            crate::desktop::Access::for_tunnel(false, crate::core::RemoteDesktop::Excluded),
        ));
        let response = crate::relay::dispatch_request(
            &TunnelRequest {
                id: "outside".to_owned(),
                method: method.to_owned(),
                path: path.to_owned(),
                body,
            },
            &router,
            crate::routes::TunnelAuth {
                account: self.account.clone(),
            },
        )
        .await;
        if (200..300).contains(&response.status) {
            return Ok(response.body);
        }
        let message = ["/error/message", "/message"]
            .into_iter()
            .find_map(|at| response.body.pointer(at).and_then(Value::as_str))
            .unwrap_or("no reason given")
            .to_owned();
        Err(OutsideError::Local {
            method,
            path: path.to_owned(),
            status: response.status,
            message,
        })
    }

    pub(super) async fn call<T: DeserializeOwned>(
        &self,
        computer: &Computer,
        method: &'static str,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, OutsideError> {
        if !computer.here {
            return Ok(self
                .app
                .machines
                .call(&computer.machine, method, path, body)
                .await?);
        }
        serde_json::from_value(self.local(method, path, body).await?).map_err(|source| {
            OutsideError::Decode {
                method,
                path: path.to_owned(),
                source,
            }
        })
    }

    pub(super) async fn tell(
        &self,
        computer: &Computer,
        method: &'static str,
        path: &str,
    ) -> Result<(), OutsideError> {
        if computer.here {
            self.local(method, path, None).await.map(drop)
        } else {
            Ok(self
                .app
                .machines
                .tell(&computer.machine, method, path)
                .await?)
        }
    }
}

#[cfg(test)]
#[path = "../../tests/outside/links.rs"]
mod tests;
