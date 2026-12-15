use super::crypto::{self, CryptoError, Envelope, Identity, Profile};
use artisan_api::EngineId;
use forge_engines::vault::Credential;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum PacketError {
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error("encode an Editor vault revision")]
    Encode(#[from] serde_json::Error),
    #[error("invalid Editor vault revision")]
    Revision,
    #[error("the Editor vault returned an earlier or conflicting credential")]
    Rollback,
    #[error("invalid Editor vault recipients")]
    Recipients,
    #[error("invalid Editor credential for {0}")]
    Credential(EngineId),
    #[error("Editor vault identity does not match this computer")]
    Identity,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Recipient {
    id: String,
    #[serde(rename = "box")]
    envelope: Envelope,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Action {
    Save,
    Grant,
    Remove,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Packet {
    version: u8,
    vault: String,
    pub engine: EngineId,
    revision: i32,
    action: Action,
    author: Profile,
    keys: Vec<Recipient>,
    ciphertext: Option<String>,
    pub signature: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct Device {
    pub machine_id: String,
    pub enabled: bool,
    pub profile: Profile,
}

#[derive(Debug, Deserialize)]
pub(super) struct Vault {
    pub id: String,
    pub owner: Option<Profile>,
    pub recovery: Option<Profile>,
    pub devices: Vec<Device>,
    pub entries: Vec<Packet>,
}

#[derive(Debug)]
pub(super) enum Entry {
    Removed,
    Waiting,
    Ready(Credential),
}

impl Vault {
    pub(super) fn recipients(&self) -> Result<Vec<&Profile>, PacketError> {
        let mut recipients: Vec<_> = self
            .owner
            .iter()
            .chain(self.recovery.iter())
            .chain(
                self.devices
                    .iter()
                    .filter(|device| device.enabled)
                    .map(|device| &device.profile),
            )
            .collect();
        recipients.sort_unstable_by_key(|profile| &profile.id);
        if !(1..=256).contains(&recipients.len())
            || recipients.windows(2).any(|pair| pair[0].id == pair[1].id)
        {
            return Err(PacketError::Recipients);
        }
        for profile in &recipients {
            profile.validate()?;
        }
        Ok(recipients)
    }

    pub(super) fn verify(&self, user: &Identity, machine: &str) -> Result<(), PacketError> {
        if !self.devices.iter().any(|device| {
            device.enabled && device.machine_id == machine && device.profile == user.profile
        }) {
            return Err(PacketError::Identity);
        }
        self.recipients()?;
        let mut seen = BTreeSet::new();
        for packet in &self.entries {
            if !seen.insert(packet.engine) {
                return Err(PacketError::Revision);
            }
            packet.verify(&self.id)?;
        }
        Ok(())
    }

    pub(super) fn verify_progress(&self, previous: &Self) -> Result<(), PacketError> {
        if self.id != previous.id {
            return Err(PacketError::Identity);
        }
        for prior in &previous.entries {
            let current = self.entry(prior.engine).ok_or(PacketError::Rollback)?;
            if current.revision < prior.revision
                || (current.revision == prior.revision && current.signature != prior.signature)
            {
                return Err(PacketError::Rollback);
            }
        }
        Ok(())
    }

    pub(super) fn entry(&self, engine: EngineId) -> Option<&Packet> {
        self.entries.iter().find(|packet| packet.engine == engine)
    }

    pub(super) fn revise(
        &self,
        user: &Identity,
        engine: EngineId,
        action: Action,
        credential: Option<&Credential>,
    ) -> Result<Packet, PacketError> {
        let current = self.entry(engine);
        let revision = current
            .map_or(0, |entry| entry.revision)
            .checked_add(1)
            .ok_or(PacketError::Revision)?;
        if action != Action::Save && current.is_none_or(|packet| packet.ciphertext.is_none()) {
            return Err(PacketError::Revision);
        }
        let mut packet = Packet {
            version: 1,
            vault: self.id.clone(),
            engine,
            revision,
            action,
            author: user.profile.clone(),
            keys: Vec::new(),
            ciphertext: None,
            signature: String::new(),
        };
        match (action, credential) {
            (Action::Remove, None) => {}
            (Action::Grant | Action::Save, Some(value))
                if value.valid() && value.engine() == engine =>
            {
                let recipients = self.recipients()?;
                if !recipients.contains(&&user.profile) {
                    return Err(PacketError::Identity);
                }
                let data_key = crypto::random_key()?;
                let purpose = packet.binding();
                let plaintext = Zeroizing::new(serde_json::to_vec(value)?);
                packet.ciphertext = Some(crypto::encrypt(&data_key, &purpose, &plaintext)?);
                for recipient in recipients {
                    let id = recipient.id.clone();
                    let envelope = recipient.wrap(&format!("{purpose}/{id}"), &data_key)?;
                    packet.keys.push(Recipient { id, envelope });
                }
            }
            _ => return Err(PacketError::Credential(engine)),
        }
        packet.signature = user.sign("editor-revision", &packet.message()?)?;
        Ok(packet)
    }
}

impl Packet {
    fn binding(&self) -> String {
        format!("editor/{}/{}/{}", self.vault, self.engine, self.revision)
    }

    fn message(&self) -> Result<Vec<u8>, PacketError> {
        let keys: Vec<_> = self
            .keys
            .iter()
            .map(|recipient| {
                (
                    &recipient.id,
                    &recipient.envelope.encapsulation,
                    &recipient.envelope.body,
                )
            })
            .collect();
        Ok(serde_json::to_vec(&(
            self.version,
            &self.vault,
            self.engine,
            self.revision,
            self.action,
            &self.author.id,
            keys,
            self.ciphertext.as_deref().map(crypto::digest),
        ))?)
    }

    pub(super) fn addressed(&self, recipients: &[&Profile]) -> bool {
        self.keys
            .iter()
            .map(|key| &key.id)
            .eq(recipients.iter().map(|profile| &profile.id))
    }

    fn verify(&self, vault: &str) -> Result<(), PacketError> {
        if self.version != 1
            || self.revision < 1
            || vault != self.vault
            || (self.action == Action::Remove) != self.ciphertext.is_none()
            || self.keys.is_empty() != self.ciphertext.is_none()
            || self.keys.len() > 256
            || self.keys.windows(2).any(|pair| pair[0].id >= pair[1].id)
            || self
                .ciphertext
                .as_ref()
                .is_some_and(|text| text.len() > 49152)
        {
            return Err(PacketError::Revision);
        }
        self.author
            .verify("editor-revision", &self.message()?, &self.signature)?;
        Ok(())
    }

    pub(super) fn open(&self, user: &Identity) -> Result<Entry, PacketError> {
        let Some(ciphertext) = &self.ciphertext else {
            return Ok(Entry::Removed);
        };
        let Some(recipient) = self.keys.iter().find(|key| key.id == user.profile.id) else {
            return Ok(Entry::Waiting);
        };
        let purpose = self.binding();
        let key = user.unwrap_key(&format!("{purpose}/{}", recipient.id), &recipient.envelope)?;
        let plaintext = crypto::decrypt(&key, &purpose, ciphertext)?;
        let credential = match serde_json::from_slice::<Credential>(&plaintext) {
            Ok(value) if value.engine() == self.engine && value.valid() => value,
            Ok(_) | Err(_) => return Err(PacketError::Credential(self.engine)),
        };
        Ok(Entry::Ready(credential))
    }
}

#[cfg(test)]
#[path = "../../tests/vault/protocol.rs"]
mod tests;
