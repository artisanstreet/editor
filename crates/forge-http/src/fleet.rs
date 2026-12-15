use artisan_account::{
    CoreMachineClient, MachineCredential,
    network::fleet::{Fleet, PROMPT},
};
use artisan_api::{EngineId, InstallState, SettingOwner};
use forge_runs::Hub;

#[derive(Debug, thiserror::Error)]
enum ApplyError {
    #[error("read {key} before applying fleet settings")]
    Read {
        key: String,
        #[source]
        source: forge_store::ReadSettingError,
    },
    #[error("write fleet setting {key}")]
    Write {
        key: String,
        #[source]
        source: forge_store::SetSettingError,
    },
    #[error("read the global instructions revision")]
    Version(#[source] forge_store::PromptVersionError),
    #[error("apply fleet instructions")]
    Prompt(#[source] Box<forge_runs::SaveGlobalPromptError>),
}

async fn apply(hub: &Hub, fleet: &Fleet) -> Result<(), ApplyError> {
    let store = hub.store();
    for (key, value) in fleet.preferences.values(SettingOwner::Forge) {
        if store
            .setting(key)
            .await
            .map_err(|source| ApplyError::Read {
                key: key.into(),
                source,
            })?
            .as_ref()
            == Some(&value)
        {
            continue;
        }
        if key == PROMPT {
            let base_version = store.prompt_version().await.map_err(ApplyError::Version)?;
            let text = value
                .as_str()
                .expect("invariant: fleet instructions were validated as text")
                .to_owned();
            hub.extensions()
                .save_global_prompt(artisan_api::SavePrompt { base_version, text })
                .await
                .map_err(|source| ApplyError::Prompt(Box::new(source)))?;
        } else {
            store
                .set_setting(key.into(), value)
                .await
                .map_err(|source| ApplyError::Write {
                    key: key.into(),
                    source,
                })?;
        }
    }
    Ok(())
}

async fn reconcile(hub: &Hub, client: &CoreMachineClient, revision: &mut Option<u64>) {
    let machine = client.machine_id();
    let fleet = match client.fleet().await {
        Ok(fleet) => fleet,
        Err(error) => {
            tracing::warn!(
                machine,
                error = diagnostics::chain(&error),
                "could not load fleet settings"
            );
            return;
        }
    };
    if *revision != Some(fleet.revision) {
        if let Err(error) = apply(hub, &fleet).await {
            tracing::warn!(
                machine,
                revision = fleet.revision,
                error = diagnostics::chain(&error),
                "could not apply fleet settings"
            );
            return;
        }
        *revision = Some(fleet.revision);
    }
    for engine in EngineId::ALL {
        if fleet.preferences.selected(engine)
            && matches!(
                hub.engines().install_state(engine),
                InstallState::Absent | InstallState::Failed { .. }
            )
            && let Err(error) = hub.engines().install(engine).await
        {
            tracing::warn!(machine,%engine,error=diagnostics::chain(&error),"could not provision fleet engine");
        }
    }
}

pub(super) async fn run(
    identity: crate::sync::MachineIdentity,
    hub: Hub,
    shutdown: tokio_util::sync::CancellationToken,
) {
    let client = match CoreMachineClient::new(
        &crate::core::core_base_url(None),
        MachineCredential::new(
            identity.account_id,
            identity.machine_id.clone(),
            identity.secret,
        ),
    ) {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(machine=%identity.machine_id,error=diagnostics::chain(&error),"could not start fleet sync");
            return;
        }
    };
    let mut revision = None;
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::select! {
        () = shutdown.cancelled() => {},
        () = async {loop {
            interval.tick().await;
            reconcile(&hub,&client,&mut revision).await;
        }} => {}
    }
}
