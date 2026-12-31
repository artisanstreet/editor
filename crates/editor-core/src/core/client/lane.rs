use artisan_account::relay_client::RelayClient;
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
pub(crate) struct Lane(Mutex<Option<Opened>>);

#[derive(Debug)]
struct Opened {
    route: Arc<RelayClient>,
    own: Arc<RelayClient>,
}

impl Lane {
    pub(super) fn over(&self, route: Arc<RelayClient>) -> Arc<RelayClient> {
        let mut opened = self
            .0
            .lock()
            .expect("invariant: choosing a lane never panics");
        if let Some(opened) = opened
            .as_ref()
            .filter(|opened| Arc::ptr_eq(&opened.route, &route))
        {
            return Arc::clone(&opened.own);
        }
        let own = Arc::new(route.lane());
        *opened = Some(Opened {
            route,
            own: Arc::clone(&own),
        });
        own
    }
}
