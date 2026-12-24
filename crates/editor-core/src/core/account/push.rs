use super::{Account, AccountPhase, CoreSessionClient, NetworkError, SessionToken, access};
use crate::core::store::Network;
use artisan_account::network::push::{Providers, Registration};

#[derive(Clone)]
pub struct PushSession {
    client: CoreSessionClient,
    session: SessionToken,
    account: String,
    network: Network,
}

impl Account {
    fn online_session(&self) -> Option<(&str, &SessionToken)> {
        if self.is_local() || !self.network.online() {
            return None;
        }
        let AccountPhase::Authenticated {
            profile,
            verified: true,
        } = &self.phase
        else {
            return None;
        };
        Some((&profile.account_id, self.session.as_ref()?))
    }

    pub fn push_session(&self) -> Option<PushSession> {
        let (account, session) = self.online_session()?;
        Some(PushSession {
            client: self.http.clone(),
            session: session.clone(),
            account: account.to_owned(),
            network: self.network,
        })
    }

    #[must_use]
    pub fn has_machine(&self, machine: &str) -> bool {
        self.profile()
            .is_some_and(|profile| access::live_machine(profile, machine).is_some())
    }
}

impl PushSession {
    #[must_use]
    pub fn is_current(&self, account: &Account) -> bool {
        account.network == self.network
            && account.online_session() == Some((&self.account, &self.session))
    }

    pub async fn providers(&self) -> Result<Providers, NetworkError> {
        self.client.push_providers(&self.session).await
    }

    pub async fn register(&self, device: &Registration) -> Result<(), NetworkError> {
        self.client.register_push(&self.session, device).await
    }
}

impl std::fmt::Debug for PushSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushSession")
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}
