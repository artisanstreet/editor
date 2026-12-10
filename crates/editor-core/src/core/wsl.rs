use crate::core::hosts::{
    self, KeepWslAwakeError, RecoverWslError, StartWslForgeError, WslProbe, WslStateError,
};
use futures::future::BoxFuture;
use std::sync::Arc;

pub trait ControlWsl: Send + Sync {
    fn probe(&self, target: Option<String>) -> BoxFuture<'static, Result<WslProbe, WslStateError>>;
    fn start_forge(&self, distro: String) -> BoxFuture<'static, Result<(), StartWslForgeError>>;
    fn restart_forge(&self, distro: String) -> BoxFuture<'static, Result<(), RecoverWslError>>;
    fn keep_awake(&self, distro: &str) -> Result<Box<dyn WslAwake>, KeepWslAwakeError>;
}

pub trait WslAwake: Send {
    fn is_awake(&mut self) -> bool;
}

#[derive(Clone)]
pub struct Wsl(Arc<dyn ControlWsl>);

#[derive(Debug, Clone, Copy)]
pub struct InstalledWsl;

#[cfg(not(target_arch = "wasm32"))]
impl ControlWsl for InstalledWsl {
    fn probe(&self, target: Option<String>) -> BoxFuture<'static, Result<WslProbe, WslStateError>> {
        Box::pin(hosts::probe_wsl(target))
    }
    fn start_forge(&self, distro: String) -> BoxFuture<'static, Result<(), StartWslForgeError>> {
        Box::pin(hosts::start_wsl_forge(distro))
    }
    fn restart_forge(&self, distro: String) -> BoxFuture<'static, Result<(), RecoverWslError>> {
        Box::pin(hosts::restart_wsl_forge(distro))
    }
    fn keep_awake(&self, distro: &str) -> Result<Box<dyn WslAwake>, KeepWslAwakeError> {
        hosts::keep_wsl_awake(distro).map(|child| -> Box<dyn WslAwake> { Box::new(child) })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl WslAwake for tokio::process::Child {
    fn is_awake(&mut self) -> bool {
        matches!(self.try_wait(), Ok(None))
    }
}

#[cfg(target_arch = "wasm32")]
impl ControlWsl for InstalledWsl {
    fn probe(
        &self,
        _target: Option<String>,
    ) -> BoxFuture<'static, Result<WslProbe, WslStateError>> {
        Box::pin(std::future::ready(Ok(WslProbe::new(Vec::new(), None))))
    }
    fn start_forge(&self, distro: String) -> BoxFuture<'static, Result<(), StartWslForgeError>> {
        Box::pin(std::future::ready(Err(hosts::browser_start_wsl_forge(
            distro,
        ))))
    }
    fn restart_forge(&self, distro: String) -> BoxFuture<'static, Result<(), RecoverWslError>> {
        Box::pin(std::future::ready(Err(RecoverWslError::Start(
            hosts::browser_start_wsl_forge(distro),
        ))))
    }
    fn keep_awake(&self, distro: &str) -> Result<Box<dyn WslAwake>, KeepWslAwakeError> {
        Err(hosts::browser_keep_wsl_awake(distro))
    }
}

impl std::fmt::Debug for Wsl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Wsl")
    }
}

impl Wsl {
    pub fn new(control: impl ControlWsl + 'static) -> Self {
        Self(Arc::new(control))
    }
    pub(crate) fn probe(
        &self,
        target: Option<String>,
    ) -> BoxFuture<'static, Result<WslProbe, WslStateError>> {
        self.0.probe(target)
    }
    pub(crate) fn start_forge(
        &self,
        distro: String,
    ) -> BoxFuture<'static, Result<(), StartWslForgeError>> {
        self.0.start_forge(distro)
    }
    pub(crate) fn restart_forge(
        &self,
        distro: String,
    ) -> BoxFuture<'static, Result<(), RecoverWslError>> {
        self.0.restart_forge(distro)
    }
    pub(crate) fn keep_awake(&self, distro: &str) -> Result<Box<dyn WslAwake>, KeepWslAwakeError> {
        self.0.keep_awake(distro)
    }
}
