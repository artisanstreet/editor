use super::{
    Client, CryptoError, Identity, PacketError, Receipt, SyncError, crypto,
    protocol::{Action, Entry, Vault},
};
use artisan_paths::private;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use std::{io::Read as _, path::Path};
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum RecoveryError {
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Packet(#[from] PacketError),
    #[error(transparent)]
    File(#[from] private::PrivateFileError),
    #[error("read the Editor recovery key file")]
    Read(#[source] std::io::Error),
    #[error("encode the Editor recovery proof")]
    Proof(#[from] serde_json::Error),
    #[error("this file is not an Editor vault recovery key")]
    Format,
    #[error("invalid Editor recovery key encoding")]
    Decode(#[source] base64::DecodeSliceError),
    #[error("this recovery key does not match your Editor vault")]
    Mismatch,
    #[error("this account already has a recovery key. Use --replace to invalidate it")]
    Exists,
    #[error("no Editor vault recovery key has been registered")]
    Missing,
    #[error("this computer needs access to the saved credentials first")]
    Waiting,
    #[error("the recovery key has not received all the saved credentials yet")]
    Incomplete,
}

fn load(path: &Path) -> Result<Identity, RecoveryError> {
    let file = std::fs::File::open(path).map_err(RecoveryError::Read)?;
    let mut code = Zeroizing::new(String::new());
    file.take(256)
        .read_to_string(&mut code)
        .map_err(RecoveryError::Read)?;
    let encoded = code
        .trim_end_matches(['\r', '\n'])
        .strip_prefix("AEV1-")
        .filter(|encoded| encoded.len() == 43)
        .ok_or(RecoveryError::Format)?;
    let mut seed = Zeroizing::new([0_u8; 32]);
    BASE64
        .decode_slice(encoded, seed.as_mut_slice())
        .map_err(RecoveryError::Decode)?;
    Ok(Identity::from_seed(&seed)?)
}

impl Client {
    async fn update_recovery(
        &self,
        vault: &Vault,
        next: Option<&Identity>,
    ) -> Result<(), RecoveryError> {
        let previous = vault.recovery.as_ref().map(|profile| &profile.id);
        let registration = if let Some(identity) = next {
            let binding = serde_json::to_vec(&(&vault.id, previous, &identity.profile.id))?;
            let signature = identity.sign("editor-recovery", &binding)?;
            Some(serde_json::json!({ "profile": identity.profile, "signature": signature }))
        } else {
            None
        };
        let request =
            serde_json::json!({ "vault": vault.id, "previous": previous, "next": registration });
        let receipt: Receipt = self
            .core
            .machine_post(
                "Editor vault recovery",
                "/v1/editor-vault/recovery",
                &self.machine.machine_id,
                &self.machine.secret,
                &request,
            )
            .await
            .map_err(SyncError::from)?;
        if receipt.id != vault.id {
            return Err(SyncError::Receipt.into());
        }
        Ok(())
    }

    pub async fn create_recovery(&self, path: &Path, replace: bool) -> Result<(), RecoveryError> {
        let vault = self.read().await?;
        if vault.recovery.is_some() && !replace {
            return Err(RecoveryError::Exists);
        }
        for packet in &vault.entries {
            if matches!(packet.open(&self.user)?, Entry::Waiting) {
                return Err(RecoveryError::Waiting);
            }
        }
        let seed = crypto::random_key()?;
        let identity = Identity::from_seed(&seed)?;
        let mut code = Zeroizing::new(String::with_capacity(49));
        code.push_str("AEV1-");
        BASE64.encode_string(seed.as_slice(), &mut code);
        code.push('\n');
        private::write_new(path, code.as_bytes())?;
        self.update_recovery(&vault, Some(&identity)).await
    }

    pub async fn revoke_recovery(&self) -> Result<(), RecoveryError> {
        let vault = self.read().await?;
        if vault.recovery.is_none() {
            return Err(RecoveryError::Missing);
        }
        self.update_recovery(&vault, None).await
    }

    pub async fn recover(&self, path: &Path) -> Result<(), RecoveryError> {
        let vault = self.read().await?;
        let identity = load(path)?;
        let expected = vault.recovery.as_ref().ok_or(RecoveryError::Missing)?;
        if *expected != identity.profile {
            return Err(RecoveryError::Mismatch);
        }
        let mut recovered = Vec::new();
        for packet in &vault.entries {
            if matches!(packet.open(&self.user)?, Entry::Waiting) {
                let Entry::Ready(value) = packet.open(&identity)? else {
                    return Err(RecoveryError::Incomplete);
                };
                recovered.push(vault.revise(
                    &self.user,
                    packet.engine,
                    Action::Save,
                    Some(&value),
                )?);
            }
        }
        for packet in recovered {
            self.write(&vault, &packet).await?;
        }
        Ok(())
    }
}
