use super::{
    BesideDraft, BesideSlot, ForgetSpooledDraftError, Holder, KeepSpooledDraftError,
    KeptBesideError, KeptDraft, Serving, Slot, SpooledDraft, TakeSpooledDraftError,
    TakeSpooledImageError,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use editor_core::config_file;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default, Deserialize, Serialize)]
struct Drafts {
    primary: Option<StoredDraft>,
    beside: BTreeMap<u64, StoredDraft>,
}

#[derive(Deserialize, Serialize)]
struct StoredDraft {
    draft: KeptDraft,
    images: Vec<String>,
}

impl StoredDraft {
    fn recover(self) -> SpooledDraft {
        SpooledDraft {
            draft: self.draft,
            images: self
                .images
                .into_iter()
                .map(|encoded| {
                    STANDARD
                        .decode(encoded)
                        .map_err(TakeSpooledImageError::BrowserDecode)
                })
                .collect(),
        }
    }
}

impl Serving {
    pub(crate) fn keep(
        &self,
        draft: KeptDraft,
        images: &[Arc<[u8]>],
        holder: Holder,
    ) -> Result<Slot, KeepSpooledDraftError> {
        let path = self.root();
        let mut drafts: Drafts =
            config_file::read(&path).map_err(KeepSpooledDraftError::BrowserRead)?;
        let slot = match holder {
            Holder::Owner(slot) => slot,
            Holder::Newcomer if drafts.primary.is_some() => Slot::Beside(BesideSlot(
                drafts
                    .beside
                    .last_key_value()
                    .map_or(1, |(number, _)| number + 1),
            )),
            Holder::Newcomer => Slot::Record,
        };
        let record = StoredDraft {
            draft,
            images: images.iter().map(|bytes| STANDARD.encode(bytes)).collect(),
        };
        match slot {
            Slot::Record => drafts.primary = Some(record),
            Slot::Beside(BesideSlot(number)) => {
                drafts.beside.insert(number, record);
            }
        }
        config_file::write(&path, &drafts).map_err(KeepSpooledDraftError::Draft)?;
        Ok(slot)
    }

    pub(crate) fn take(&self) -> Result<Option<SpooledDraft>, TakeSpooledDraftError> {
        let path = self.root();
        let drafts: Drafts = config_file::read(&path)
            .map_err(|source| TakeSpooledDraftError::BrowserRead { path, source })?;
        Ok(drafts.primary.map(StoredDraft::recover))
    }

    pub(crate) fn kept_beside(&self) -> Vec<Result<BesideDraft, KeptBesideError>> {
        match config_file::read::<Drafts>(&self.root()) {
            Ok(drafts) => drafts
                .beside
                .into_iter()
                .map(|(number, record)| {
                    Ok(BesideDraft {
                        slot: BesideSlot(number),
                        spooled: record.recover(),
                    })
                })
                .collect(),
            Err(error) => vec![Err(KeptBesideError::BrowserRead(error))],
        }
    }

    pub(crate) fn forget(&self, slot: Slot) -> Result<(), ForgetSpooledDraftError> {
        let path = self.root();
        let mut drafts: Drafts =
            config_file::read(&path).map_err(ForgetSpooledDraftError::BrowserRead)?;
        match slot {
            Slot::Record => drafts.primary = None,
            Slot::Beside(BesideSlot(number)) => {
                drafts.beside.remove(&number);
            }
        }
        config_file::write(&path, &drafts).map_err(ForgetSpooledDraftError::BrowserWrite)
    }

    pub(crate) fn sweep_tombstones(&self) -> Result<(), ForgetSpooledDraftError> {
        Ok(())
    }
}
