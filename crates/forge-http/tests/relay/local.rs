use super::super::relay_tests::{
    ADMITTED_CLIENT, FORGE_SECRET, PeerCheck, b64u, forge_ml_dsa_key, public_key, stub_core,
};
use super::super::tests::{ACCOUNT, MACHINE, test_app};
use artisan_account::relay_client::{Carrier, RelayClient, TicketIssuer};
use artisan_account::{CoreSessionClient, MachineAccount, MachineKeypair, RelayHop, SessionToken};

const OTHER_MACHINE: &str = "mch_22222222222222222222222222";

struct LocalForge {
    address: std::net::SocketAddr,
    core: test_support::http::StubServer,
    _serve: tokio_util::task::AbortOnDropHandle<()>,
    _data: [tempfile::TempDir; 2],
}

async fn enrolled_forge() -> LocalForge {
    let data = tempfile::tempdir().unwrap();
    let account = MachineAccount::Enrolled {
        key: MachineKeypair::from_secret(FORGE_SECRET).unwrap(),
        machine_id: MACHINE.into(),
        account_id: ACCOUNT.into(),
        email: None,
    };
    std::fs::write(data.path().join("ast_account.json"), account.encode()).unwrap();
    let core = stub_core(PeerCheck::Direct).await;
    let (app_dir, app) = test_app();
    let router = super::router(
        app,
        data.path().to_owned(),
        crate::core::CoreClient::new(core.url()).unwrap(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serve = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    LocalForge {
        address,
        core,
        _serve: tokio_util::task::AbortOnDropHandle::new(serve),
        _data: [data, app_dir],
    }
}

async fn connect(forge: &LocalForge, machine: &str) -> Result<RelayClient, String> {
    connect_with_ticket(forge, machine, "rtk_stub").await
}

async fn connect_with_ticket(
    forge: &LocalForge,
    machine: &str,
    ticket: &str,
) -> Result<RelayClient, String> {
    Box::pin(RelayClient::connect(
        Carrier::Relay {
            base_url: format!("ws://{}", forge.address),
        },
        ACCOUNT,
        machine,
        artisan_account::relay_client::InitialTicket::Issued {
            ticket,
            cnf_secret: &ADMITTED_CLIENT,
        },
        artisan_account::network::EnrolledKeys {
            ed25519_x: &b64u(&public_key(&FORGE_SECRET)),
            ml_dsa: Some(&forge_ml_dsa_key()),
        },
        TicketIssuer::Person {
            core: CoreSessionClient::new(forge.core.url()).unwrap(),
            session: SessionToken::new("session".into()),
        },
    ))
    .await
    .map_err(|error| diagnostics::chain(&error))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_editor_on_the_same_machine_reaches_forge_without_the_hosted_relay() {
    let forge = enrolled_forge().await;
    let client = Box::pin(connect(&forge, MACHINE))
        .await
        .expect("the local route admits a client Core vouches for");
    assert_eq!(
        client.hop(),
        Some(RelayHop::Local),
        "the Editor labels this connection direct, not ADR"
    );
    let engines = client
        .raw_bytes("GET", "/engines", None, 1 << 20)
        .await
        .expect("a call over the local route reaches Forge");
    let engines: serde_json::Value =
        serde_json::from_slice(&engines).expect("Forge answers /engines with JSON");
    assert!(engines.is_array(), "{engines:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_session_cannot_reuse_a_known_key_with_the_wrong_ticket() {
    let forge = enrolled_forge().await;
    let refused = Box::pin(connect_with_ticket(&forge, MACHINE, "rtk_wrong_ticket"))
        .await
        .expect_err("a session must present the ticket Core issued for its channel");
    assert!(refused.contains("closed"), "{refused}");
    Box::pin(connect(&forge, MACHINE))
        .await
        .expect("the matching ticket still opens a channel");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_route_to_another_machine_is_refused_so_the_bridge_uses_the_hosted_relay() {
    let forge = enrolled_forge().await;
    let refused = Box::pin(connect(&forge, OTHER_MACHINE))
        .await
        .expect_err("this Forge only answers for its own machine");
    assert!(refused.contains("404"), "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn folder_selection_survives_a_new_relay_connection_and_closes_after_registration() {
    use artisan_folders::{Failure, Folder, FolderId, Opened, Selection};
    let forge = enrolled_forge().await;
    let client = Box::pin(connect(&forge, MACHINE)).await.unwrap();
    let opened = client
        .raw_bytes("POST", "/fs/folders/open", None, 1 << 20)
        .await
        .unwrap();
    let opened = serde_json::from_slice::<Result<Opened, Failure>>(&opened)
        .unwrap()
        .unwrap();
    let selection = Selection {
        session: opened.session,
        folder: opened.home.last().map_or(FolderId::ROOT, |home| home.id),
    };
    drop(client);
    let client = Box::pin(connect(&forge, MACHINE)).await.unwrap();
    let list = async || {
        let folders = client
            .raw_bytes(
                "POST",
                "/fs/folders/list",
                Some(serde_json::to_value(selection).unwrap()),
                32 << 20,
            )
            .await
            .unwrap();
        serde_json::from_slice::<Result<Vec<Folder>, Failure>>(&folders).unwrap()
    };
    list().await.unwrap();
    let id = artisan_api::ProjectId::new();
    let project = client
        .raw_bytes(
            "POST",
            &format!("/projects/{id}/folder"),
            Some(serde_json::to_value(selection).unwrap()),
            1 << 20,
        )
        .await
        .unwrap();
    let project = serde_json::from_slice::<Result<artisan_api::Project, Failure>>(&project)
        .unwrap()
        .unwrap();
    assert_eq!(project.id, id);
    assert_eq!(
        std::path::Path::new(&project.path).canonicalize().unwrap(),
        std::env::home_dir().unwrap().canonicalize().unwrap()
    );
    client
        .raw_bytes(
            "POST",
            "/fs/folders/close",
            Some(serde_json::to_value(opened.session).unwrap()),
            1 << 20,
        )
        .await
        .unwrap();
    assert_eq!(list().await.unwrap_err(), Failure::Expired);
}
