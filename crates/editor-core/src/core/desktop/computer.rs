use crate::core::ae::{Ae, AeError};
use artisan_api::desktop::computer::{Admission, Report};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    SetUp,
    AskForPermissions,
    Admit(Admission),
    Remove,
}

impl Step {
    const fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::SetUp => &["desktop", "install"],
            Self::AskForPermissions => &["desktop", "permissions"],
            Self::Admit(Admission::Ask) => &["desktop", "access", "ask"],
            Self::Admit(Admission::Unattended) => &["desktop", "access", "unattended"],
            Self::Remove => &["desktop", "remove"],
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CheckComputerError {
    #[error("ask how remote desktop is set up here")]
    Ask(#[source] AeError),
    #[error("read how remote desktop is set up here")]
    Read(#[source] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
#[error("change remote desktop on this computer ({step:?})")]
pub struct ChangeComputerError {
    step: Step,
    #[source]
    source: AeError,
}

#[derive(Clone, Debug)]
pub struct ThisComputer(pub(crate) Ae);

impl ThisComputer {
    pub async fn check(&self) -> Result<Report, CheckComputerError> {
        let report = self
            .0
            .run(&["desktop", "status", "--json"])
            .await
            .map_err(CheckComputerError::Ask)?;
        serde_json::from_str(&report).map_err(CheckComputerError::Read)
    }

    pub async fn change(&self, step: Step) -> Result<(), ChangeComputerError> {
        self.0
            .run(step.arguments())
            .await
            .map(drop)
            .map_err(|source| ChangeComputerError { step, source })
    }
}
