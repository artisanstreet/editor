#[path = "../src/sessions.rs"]
pub mod sessions;

use artisan_account::network::SessionToken;
use sessions::{OpenSessionError, Session, Sessions};
use std::{fs, time::Duration};

#[test]
fn failed_session_writes_leave_capacity_and_renewals_available_for_retry() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("sessions.json");
    let store = Sessions::load(path.clone(), 1).unwrap();
    let session = || Session {
        account: "local".into(),
        token: SessionToken::new(String::new()),
    };
    let ttl = Duration::from_hours(1);
    fs::create_dir(&path).unwrap();
    assert!(matches!(
        store.insert("first".into(), session(), ttl),
        Err(OpenSessionError::Save(_))
    ));
    fs::remove_dir(&path).unwrap();
    store.insert("second".into(), session(), ttl).unwrap();
    let previous = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let renewed = Duration::from_hours(4);
    assert!(store.renew("second", renewed).is_err());
    fs::remove_dir(&path).unwrap();
    assert!(store.renew("second", renewed).unwrap().is_some());
    assert_ne!(fs::read(&path).unwrap(), previous);
    let restarted = Sessions::load(path, 1).unwrap();
    assert!(restarted.renew("first", ttl).unwrap().is_none());
    assert_eq!(
        restarted.renew("second", ttl).unwrap().unwrap().account,
        "local"
    );
    restarted.remove("second").unwrap();
    assert!(restarted.renew("second", ttl).unwrap().is_none());
}
