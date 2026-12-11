use super::{HostCompletion, HostData, HostMessage};
use crate::core::client::{CallError, ForgeFault};
use crate::core::runtime::AbortOnDropHandle;

#[derive(Debug, Default)]
pub enum ForgeUpdate {
    #[default]
    Idle,
    Asking(AbortOnDropHandle<()>),
    Updating,
    Unsupported,
    Failed(crate::core::Problem),
}

impl HostData {
    #[must_use]
    pub const fn forge_update(&self) -> &ForgeUpdate {
        &self.forge_update
    }

    pub fn update_forge(&mut self) {
        if matches!(
            self.forge_update,
            ForgeUpdate::Asking(_) | ForgeUpdate::Updating
        ) {
            return;
        }
        let client = self.client.clone();
        let sender = self.delivery.sender().map(HostMessage::completion);
        let task = crate::core::runtime::runtime().spawn(async move {
            let result = client.update_forge().await;
            sender.offer(HostCompletion::ForgeUpdate(result)).await;
        });
        self.forge_update = ForgeUpdate::Asking(AbortOnDropHandle::new(task));
    }

    pub(super) fn finish_forge_update(&mut self, result: Result<(), CallError>) {
        self.forge_update = match result {
            Ok(()) => ForgeUpdate::Updating,
            Err(error) if already_updating(&error) => ForgeUpdate::Updating,
            Err(error) if error.fault() == ForgeFault::Unrecognised => {
                tracing::info!(host = %self.id, "this Forge can't update itself on request");
                ForgeUpdate::Unsupported
            }
            Err(error) => {
                tracing::warn!(
                    host = %self.id,
                    error = %::diagnostics::chain(&error),
                    "couldn't ask Forge to update"
                );
                ForgeUpdate::Failed(crate::core::Problem::caused_by(
                    "Couldn't ask Forge to update.",
                    &error,
                ))
            }
        };
    }

    pub(super) fn forge_update_connection_changed(&mut self) {
        if self.is_live() {
            self.forge_update = ForgeUpdate::Idle;
        }
    }
}

fn already_updating(error: &CallError) -> bool {
    error
        .refused()
        .is_some_and(|failure| failure.code() == artisan_api::ErrorCode::Conflict)
}
