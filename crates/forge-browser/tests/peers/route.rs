use super::*;

const START: Timestamp = 1_800_000_000_000;

fn browser(id: &str, name: &str, connection: BrowserConnection) -> PeerBrowser {
    PeerBrowser {
        id: BrowserId::from(id),
        name: name.to_owned(),
        connection,
    }
}

fn connected(id: &str, name: &str, since: Timestamp) -> PeerBrowser {
    browser(
        id,
        name,
        BrowserConnection::Connected {
            since,
            product: "Helium 138".to_owned(),
        },
    )
}

fn offline(id: &str, name: &str) -> PeerBrowser {
    browser(id, name, BrowserConnection::Offline { last_seen: START })
}

fn on(machine: &str, browser: PeerBrowser) -> Peer {
    Peer {
        machine: ReachableMachine {
            id: machine.to_owned(),
            label: machine.to_owned(),
            key_x: String::new(),
            ml_dsa_key: None,
        },
        browser,
    }
}

fn here(browsers: Vec<PeerBrowser>) -> Standing {
    Standing::Serving {
        browsers,
        working_in: None,
    }
}

fn knowing(peers: &[Peer]) -> Routes {
    let mut routes = Routes::default();
    routes.learn(peers.to_vec());
    routes
}

#[test]
fn a_browser_on_this_machine_comes_before_one_elsewhere() {
    let mut routes = knowing(&[on("mini", connected("m", "Mac", START + 5))]);
    let thread = ThreadId::new();
    let local = here(vec![connected("d", "Desktop", START)]);
    assert_eq!(
        routes.choose(&thread, None, &local, START).unwrap(),
        Place::Here(None)
    );
}

#[test]
fn without_one_here_the_most_recently_connected_browser_elsewhere_is_used_and_kept() {
    let older = on("mini", connected("m", "Mac", START));
    let newer = on("laptop", connected("l", "Laptop", START + 5));
    let mut routes = knowing(&[older, newer.clone(), on("nas", offline("n", "Nas"))]);
    let thread = ThreadId::new();
    let away = here(vec![offline("d", "Desktop")]);
    assert_eq!(
        routes.choose(&thread, None, &away, START).unwrap(),
        Place::There(newer.clone())
    );

    routes.learn(vec![
        on("mini", connected("m", "Mac", START + 50)),
        newer.clone(),
    ]);
    let back = here(vec![connected("d", "Desktop", START + 60)]);
    assert_eq!(
        routes.choose(&thread, None, &back, START + 60).unwrap(),
        Place::There(newer),
        "a thread stays with the browser that holds its tabs"
    );
    assert_eq!(
        routes
            .choose(&thread, None, &back, START + 60 + PIN_IDLE_MS)
            .unwrap(),
        Place::Here(None),
        "an idle thread goes back to a browser on its own machine"
    );
}

#[test]
fn an_offline_selection_keeps_the_browser_that_holds_the_threads_tabs() {
    let mac = on("mini", connected("m", "Mac", START));
    let mut routes = knowing(&[mac.clone(), on("laptop", offline("l", "Laptop"))]);
    let thread = ThreadId::new();
    let local = here(vec![connected("d", "Desktop", START), offline("w", "Work")]);
    assert_eq!(
        routes.choose(&thread, Some("Mac"), &local, START).unwrap(),
        Place::There(mac.clone())
    );
    for name in ["Work", "Laptop"] {
        let failure = routes
            .choose(&thread, Some(name), &local, START + 1)
            .unwrap_err();
        assert!(failure.0.contains(name));
        assert_eq!(
            routes.choose(&thread, None, &local, START + 2).unwrap(),
            Place::There(mac.clone())
        );
    }
}

#[test]
fn a_named_browser_is_used_until_the_thread_names_another() {
    let mac = on("mini", connected("m", "Helium on the Mac", START));
    let mut routes = knowing(std::slice::from_ref(&mac));
    let thread = ThreadId::new();
    let local = here(vec![connected("d", "Desktop", START)]);
    let mut choose = |wanted: Option<&str>| routes.choose(&thread, wanted, &local, START).unwrap();
    assert_eq!(
        choose(Some(" helium on the mac ")),
        Place::There(mac.clone())
    );
    assert_eq!(choose(None), Place::There(mac));
    assert_eq!(choose(Some("d")), Place::Here(Some(BrowserId::from("d"))));
    assert_eq!(choose(None), Place::Here(None));
}

#[test]
fn a_name_that_fits_no_browser_or_several_is_refused_with_what_to_do() {
    let mut routes = knowing(&[
        on("mini", connected("m", "Chrome", START)),
        on("laptop", connected("l", "Helium", START)),
    ]);
    let local = here(vec![connected("d", "chrome", START)]);
    let mut refused = |wanted: &str| {
        routes
            .choose(&ThreadId::new(), Some(wanted), &local, START)
            .unwrap_err()
            .0
    };
    let several = refused("Chrome");
    assert!(several.contains("More than one browser"), "{several}");
    let none = refused("Safari");
    assert!(none.contains("No browser is called"), "{none}");
    assert!(none.contains("chrome, Chrome, Helium"), "{none}");
}

#[test]
fn a_browser_removed_elsewhere_is_no_longer_used() {
    let mut routes = knowing(&[on("mini", connected("m", "Mac", START))]);
    let thread = ThreadId::new();
    let nothing = here(Vec::new());
    routes.choose(&thread, None, &nothing, START).unwrap();
    routes.forget(&BrowserId::from("m"));
    let refused = routes.choose(&thread, None, &nothing, START).unwrap_err().0;
    assert!(refused.contains("No browser is paired"), "{refused}");
}

#[tokio::test]
async fn a_failed_initial_dial_never_polls_for_a_browser_call_that_was_not_sent() {
    use crate::peers::{PeerCallError, Peers};
    use artisan_account::{CoreMachineClient, MachineCredential};
    use forge_mcp::machines::Machines;
    use tokio::time::{Duration, timeout};

    let core = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = core.local_addr().unwrap();
    let endpoint = CoreMachineClient::new(
        &format!("http://{address}"),
        MachineCredential::new("account".into(), "desktop".into(), [1; 32]),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let hub = forge_runs::Hub::new(
        forge_store::Store::open(dir.path()).unwrap(),
        forge_engines::Engines::new(dir.path()),
        dir.path().into(),
    );
    let peers = Peers::new(
        Machines::enrolled(endpoint, format!("ws://{address}")),
        crate::Broker::new(hub, address, "test".to_owned()),
    );
    let caller = ThreadId::new();
    let laptop = on("Laptop", connected("b", "Chrome", START));
    let request = peers.call(&caller, "Review", &laptop, &crate::command::Command::Tabs);
    tokio::pin!(request);
    let failed = timeout(Duration::from_secs(10), async {
        tokio::select! {
            answer = &mut request => panic!("expected a dial attempt, got {answer:?}"),
            connection = core.accept() => drop(connection.unwrap()),
        }
        tokio::select! {
            answer = &mut request => answer.unwrap_err(),
            connection = core.accept() => panic!("unexpected second dial {connection:?}"),
        }
    })
    .await
    .unwrap();
    assert!(matches!(failed, PeerCallError::Dial { .. }), "{failed}");
}
