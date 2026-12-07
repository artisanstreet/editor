use editor_core::hosts::{
    KeepWslAwakeError, RecoverWslError, StartWslForgeError, WslProbe, WslStateError,
};
use editor_core::{ControlWsl, WslAwake};
use futures::future::BoxFuture;

#[derive(Clone, Debug, Default)]
pub struct RecordedWsl;

struct Awake;

impl WslAwake for Awake {
    fn is_awake(&mut self) -> bool {
        true
    }
}

impl ControlWsl for RecordedWsl {
    fn probe(
        &self,
        _target: Option<String>,
    ) -> BoxFuture<'static, Result<WslProbe, WslStateError>> {
        Box::pin(async { Ok(WslProbe::new(Vec::new(), None)) })
    }
    fn start_forge(&self, _distro: String) -> BoxFuture<'static, Result<(), StartWslForgeError>> {
        Box::pin(async { Ok(()) })
    }
    fn restart_forge(&self, _distro: String) -> BoxFuture<'static, Result<(), RecoverWslError>> {
        Box::pin(async { Ok(()) })
    }
    fn keep_awake(&self, _distro: &str) -> Result<Box<dyn WslAwake>, KeepWslAwakeError> {
        Ok(Box::new(Awake))
    }
}
