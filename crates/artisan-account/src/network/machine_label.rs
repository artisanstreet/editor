use super::{CoreSessionClient, NetworkError, SessionToken};
use serde::{Deserialize, Serialize};

const LONGEST: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct MachineLabel(String);

impl MachineLabel {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut units = 0;
        let kept: String = text
            .trim()
            .chars()
            .take_while(|character| {
                units += character.len_utf16();
                units <= LONGEST
            })
            .collect();
        let kept = kept.trim_end();
        (!kept.is_empty()).then(|| Self(kept.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Serialize)]
struct Rename<'a> {
    label: &'a MachineLabel,
}

#[derive(Deserialize)]
struct Renamed {
    label: String,
}

impl CoreSessionClient {
    pub async fn rename_machine(
        &self,
        session: &SessionToken,
        machine_id: &str,
        label: &MachineLabel,
    ) -> Result<String, NetworkError> {
        let renamed: Renamed = self
            .post(
                &format!("/v1/machines/{machine_id}/rename"),
                &Rename { label },
                Some(session),
                "rename the computer",
            )
            .await?;
        Ok(renamed.label)
    }
}
