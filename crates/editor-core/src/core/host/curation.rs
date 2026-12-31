use super::{HostData, HostSwitch};
use crate::core::runtime::AbortOnDropHandle;

#[derive(Debug, Default)]
pub(super) enum Handover {
    #[default]
    Waiting,
    Offered {
        _task: AbortOnDropHandle<()>,
    },
}

impl HostData {
    pub(in crate::core) fn hand_over_curation(&mut self, curated: bool) {
        let key = HostSwitch::CuratedModels.key();
        if self.is_live()
            && self.setting(key).is_none()
            && matches!(self.settings.curation, Handover::Waiting)
        {
            let client = self.client.clone();
            let host = self.id.clone();
            let task = crate::core::runtime::runtime().spawn(async move {
                if let Err(error) = client.set_setting(key, &curated.into()).await {
                    tracing::warn!(
                        %host,
                        error = %::diagnostics::chain(&error),
                        "Forge didn't take over the curated models choice"
                    );
                }
            });
            self.settings.curation = Handover::Offered {
                _task: AbortOnDropHandle::new(task),
            };
        }
    }
}
