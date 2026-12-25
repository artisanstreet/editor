#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::wire::Tool;
use crate::wire::{Answer, Call, Outcome};
use cua_driver_sdk::{
    ConfiguredDriverOptions, CuaDriver, CuaDriverSession, DriverAuthorizationAction,
    DriverAuthorizationDecision, DriverAuthorizationHost, DriverAuthorizationHostError,
    DriverAuthorizationRequest, DriverError, RuntimeAuthorizationOptions, SessionPermissionMode,
    ToolResult, TrustedSessionOptions,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

const SESSION_SECONDS: u64 = 24 * 60 * 60;
const IDLE_SECONDS: u64 = 60 * 60;
const SENT_WITHOUT_HANDBACK: &str = "input may have been sent";
const MOVED_BEFORE_INPUT: &str = "desktop changed during native validation";

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("open cua-driver")]
    Driver(#[source] DriverError),
}

struct Decline;

#[async_trait::async_trait]
impl DriverAuthorizationHost for Decline {
    async fn authorize(
        &self,
        request: DriverAuthorizationRequest,
    ) -> Result<DriverAuthorizationDecision, DriverAuthorizationHostError> {
        eprintln!("declined a {} action", request.risk_class);
        Ok(DriverAuthorizationDecision {
            action: DriverAuthorizationAction::Deny,
            request_digest: request.request_digest,
        })
    }
}

type Entered = Result<Arc<CuaDriverSession>, String>;

pub struct Agents {
    driver: Arc<CuaDriver>,
    sessions: Mutex<HashMap<String, Arc<CuaDriverSession>>>,
}

impl Agents {
    pub fn start() -> Result<Self, StartError> {
        let driver = CuaDriver::create_configured_with_authorization_host(
            ConfiguredDriverOptions {
                authorization: RuntimeAuthorizationOptions {
                    allowed_modes: vec![SessionPermissionMode::Standard],
                    compatibility_mode: SessionPermissionMode::Standard,
                    compatibility_capability_manifest_path: None,
                    unrestricted_acknowledged: false,
                    max_session_ttl_seconds: SESSION_SECONDS,
                    max_idle_ttl_seconds: IDLE_SECONDS,
                },
            },
            Arc::new(Decline),
        )
        .map_err(StartError::Driver)?;
        Ok(Self {
            driver,
            sessions: Mutex::default(),
        })
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<String, Arc<CuaDriverSession>>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn enter(&self, agent: &str) -> Entered {
        let mut sessions = self.sessions();
        if let Some(session) = sessions.get(agent) {
            return Ok(Arc::clone(session));
        }
        let session = self
            .driver
            .create_trusted_session(TrustedSessionOptions {
                public_session: agent.to_owned(),
                mode: SessionPermissionMode::Standard,
                ttl_seconds: SESSION_SECONDS,
                idle_ttl_seconds: IDLE_SECONDS,
                capability_manifest_path: None,
            })
            .map_err(|error| crate::chain(&error))?;
        sessions.insert(agent.to_owned(), Arc::clone(&session));
        Ok(session)
    }

    pub fn leave(&self, agent: &str) {
        if let Some(session) = self.sessions().remove(agent) {
            session.close();
        }
    }

    pub async fn close(&self) {
        let sessions = std::mem::take(&mut *self.sessions());
        for session in sessions.into_values() {
            session.close();
        }
        if let Err(error) = self.driver.shutdown().await {
            eprintln!("close cua-driver: {}", crate::chain(&error));
        }
    }
}

fn code_for(text: &str) -> Option<&'static str> {
    if text.starts_with(SENT_WITHOUT_HANDBACK) {
        Some("sent_without_handback")
    } else if cfg!(target_os = "linux") && text == MOVED_BEFORE_INPUT {
        Some("stale_geometry")
    } else {
        None
    }
}

fn settle(result: ToolResult) -> Outcome {
    let data = match result
        .structured_json
        .as_deref()
        .map(serde_json::from_str::<Value>)
    {
        Some(Ok(data)) => data,
        Some(Err(error)) => {
            return Outcome::Failed {
                code: Some("unreadable_answer".to_owned()),
                text: error.to_string(),
                data: Value::Null,
            };
        }
        None => Value::Null,
    };
    if result.is_error {
        Outcome::Failed {
            code: result
                .error_code
                .or_else(|| code_for(&result.text).map(str::to_owned)),
            text: result.text,
            data,
        }
    } else {
        Outcome::Done {
            data,
            picture: result
                .images
                .into_iter()
                .next()
                .map(|image| image.data_base64),
        }
    }
}

pub async fn perform(agent: Entered, call: Call) -> Answer {
    let failed = |code: &str, text: String| Outcome::Failed {
        code: Some(code.to_owned()),
        text,
        data: Value::Null,
    };
    #[cfg(target_os = "linux")]
    if call.tool == Tool::BringToFront {
        return Answer {
            id: call.id,
            outcome: crate::linux::bring(call.arguments.get()).await,
        };
    }
    #[cfg(target_os = "macos")]
    let keyboard = if call.tool == Tool::TypeText {
        Some(crate::keyboard::PlainKeyboard::hold().await)
    } else {
        None
    };
    #[cfg(target_os = "macos")]
    let before = (call.tool == Tool::BringToFront)
        .then(crate::front::focused)
        .flatten();
    #[cfg(target_os = "macos")]
    let arguments = if call.tool == Tool::BringToFront {
        crate::front::named(call.arguments.get())
    } else {
        call.arguments.get().to_owned()
    };
    #[cfg(not(target_os = "macos"))]
    let arguments = call.arguments.get().to_owned();
    let outcome = match agent {
        Err(text) => failed("session_unavailable", text),
        Ok(session) => match session
            .call_tool(call.tool.name().to_owned(), arguments)
            .await
        {
            Ok(result) => settle(result),
            Err(error) => failed("driver_error", crate::chain(&error)),
        },
    };
    #[cfg(target_os = "macos")]
    if let Some(keyboard) = keyboard {
        keyboard.release().await;
    }
    #[cfg(target_os = "macos")]
    let outcome = if call.tool == Tool::BringToFront {
        crate::front::remembering(outcome, before)
    } else {
        outcome
    };
    #[cfg(target_os = "linux")]
    let outcome = if call.tool == Tool::ListWindows {
        crate::linux::programs(outcome)
    } else if call.tool == Tool::GetWindowState {
        crate::linux::placed(crate::linux::with_open_menus(outcome).await)
    } else {
        outcome
    };
    Answer {
        id: call.id,
        outcome,
    }
}
