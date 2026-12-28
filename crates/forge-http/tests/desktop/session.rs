use super::{BODY_LIMIT, CONTENT_TYPE};
use crate::{
    core::RemoteDesktop,
    desktop::{
        Access,
        place::{Desktop, Here},
    },
    routes::{App, TunnelAuth, router},
};
use artisan_api::{
    State,
    desktop::{
        Failure, Reply as OlderReply, Support,
        shared::{
            Access as Entrance, EntryFailure, Envelope, HostPlatform, PROTOCOL, Place, Refusal,
            Reply, Request, SESSION_PATH, Setup,
        },
    },
};
use axum::{Extension, body::Body, http::StatusCode};
use desktop_service::{
    ipc::{
        Access as ServiceAccess, BrokerEvent, BrokerRequest, Endpoint, ForgeMessage, greet,
        receive, send, send_bytes,
    },
    platform::Connector,
};
use std::{io, sync::Arc, time::Duration};
use tokio::io::DuplexStream;
use tower::ServiceExt as _;

const RECORDED_OPEN: &str = r#""Open""#;
const RECORDED_UPDATE: &str = r#"{"Update":{"session":"0123","sequence":7,"poll":{"capture":true,"mbps":null,"quality":"Clarity","keyboard":"Familiar","events":[{"kind":"Move","x":10,"y":20},{"kind":"Key","code":0,"flags":0,"down":true}]}}}"#;
const RECORDED_CLOSE: &str = r#"{"Close":{"session":"0123"}}"#;

#[derive(Clone, Copy)]
enum Service {
    Absent,
    Older,
    Running(ServiceAccess),
}

impl Connector for Service {
    type Stream = DuplexStream;
    type Error = io::Error;

    fn connect(&self) -> impl Future<Output = io::Result<DuplexStream>> + Send {
        let service = *self;
        async move {
            let (forge, mut broker) = tokio::io::duplex(64 * 1024);
            match service {
                Self::Absent => return Err(io::ErrorKind::NotFound.into()),
                Self::Older => {
                    tokio::spawn(async move {
                        send_bytes(
                            &mut broker,
                            br#"{"protocols":{"oldest":0,"newest":0},"version":"0.0.1"}"#,
                            1024,
                        )
                        .await
                        .unwrap();
                        receive::<serde_json::Value>(&mut broker).await.unwrap();
                    });
                }
                Self::Running(access) => {
                    tokio::spawn(async move {
                        greet(&mut broker).await.unwrap();
                        let asked: BrokerRequest = receive(&mut broker).await.unwrap();
                        assert!(matches!(asked, BrokerRequest::Attach { .. }));
                        let event = ForgeMessage::Event(BrokerEvent::Access(access));
                        send(&mut broker, &event).await.unwrap();
                        std::future::pending::<()>().await;
                    });
                }
            }
            Ok(forge)
        }
    }

    fn link(&self, _endpoint: &Endpoint) -> impl Future<Output = io::Result<DuplexStream>> + Send {
        std::future::ready(Err(io::ErrorKind::NotFound.into()))
    }
}

async fn app(
    service: Service,
    platform: HostPlatform,
    expected: Setup,
) -> (tempfile::TempDir, App) {
    let here = Here::start(service, platform);
    let mut facts = here.facts();
    tokio::time::timeout(
        Duration::from_secs(5),
        facts.wait_for(|facts| facts.host.setup == expected),
    )
    .await
    .expect("the service answers")
    .expect("the link stays");
    let (dir, app) = crate::relay::tests::test_app();
    (
        dir,
        App {
            desktop: Arc::new(Desktop::Here(here)),
            ..app
        },
    )
}

struct Answer {
    status: StatusCode,
    kind: String,
    bytes: Vec<u8>,
}

async fn call(app: &App, grant: Option<Access>, method: &str, path: &str, body: Body) -> Answer {
    let mut router = router(app.clone());
    if let Some(grant) = grant {
        router = router.layer(Extension(grant));
    }
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(body)
        .unwrap();
    request.extensions_mut().insert(TunnelAuth {
        account: "viewer".into(),
    });
    let response = router.oneshot(request).await.unwrap();
    Answer {
        status: response.status(),
        kind: response
            .headers()
            .get("content-type")
            .map_or_default(|kind| kind.to_str().unwrap().to_owned()),
        bytes: axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    }
}

async fn ask(app: &App, grant: Access, request: Request) -> Reply {
    let body = Envelope::new(request).encode().unwrap();
    let answer = call(app, Some(grant), "POST", SESSION_PATH, body.into()).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.kind, CONTENT_TYPE);
    Envelope::<Reply>::decode(&answer.bytes).unwrap().message
}

const fn hello() -> Request {
    Request::Hello { versions: PROTOCOL }
}

const fn ready(access: Entrance) -> Setup {
    Setup::Ready { access }
}

#[tokio::test]
async fn a_viewer_learns_the_platform_and_whether_someone_must_approve() {
    let setup = ready(Entrance::AskSomeone);
    let (_dir, app) = app(
        Service::Running(ServiceAccess::AskSomeone),
        HostPlatform::Windows,
        setup.clone(),
    )
    .await;
    let Reply::Welcome { host, .. } = ask(&app, Access::Direct, hello()).await else {
        panic!("the computer welcomes a viewer");
    };
    assert_eq!(host.platform, HostPlatform::Windows);
    assert_eq!(host.setup, setup);
}

#[tokio::test]
async fn a_plan_without_remote_desktop_is_refused_in_both_protocols() {
    let (_dir, app) = app(
        Service::Running(ServiceAccess::Unattended),
        HostPlatform::Linux,
        ready(Entrance::Unattended),
    )
    .await;
    let grant = Access::for_tunnel(true, RemoteDesktop::Excluded);
    assert_eq!(
        ask(&app, grant, hello()).await,
        Reply::Refused(Refusal::Entry(EntryFailure::PlanRequired))
    );
    let older = call(&app, Some(grant), "POST", "/desktop", RECORDED_OPEN.into()).await;
    assert!(matches!(
        serde_json::from_slice(&older.bytes).unwrap(),
        OlderReply::Failed(Failure::PlusRequired)
    ));
}

#[tokio::test]
async fn requests_recorded_from_released_viewers_still_get_replies_they_can_read() {
    let (_dir, app) = app(
        Service::Running(ServiceAccess::Unattended),
        HostPlatform::Linux,
        ready(Entrance::Unattended),
    )
    .await;
    for (recorded, expected) in [
        (RECORDED_UPDATE, Failure::Expired),
        (RECORDED_CLOSE, Failure::Expired),
    ] {
        let answer = call(
            &app,
            Some(Access::Direct),
            "POST",
            "/desktop",
            recorded.into(),
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{recorded}");
        match serde_json::from_slice(&answer.bytes).unwrap() {
            OlderReply::Failed(failure) => assert_eq!(
                std::mem::discriminant(&failure),
                std::mem::discriminant(&expected),
                "{recorded}"
            ),
            OlderReply::Closed => assert_eq!(recorded, RECORDED_CLOSE),
            OlderReply::AwaitingApproval
            | OlderReply::ClipboardFailed(_)
            | OlderReply::Opened(_)
            | OlderReply::Frame(_) => panic!("unexpected reply to {recorded}"),
        }
    }
}

#[tokio::test]
async fn a_missing_or_older_service_says_what_to_do() {
    for (service, setup, failure) in [
        (
            Service::Absent,
            Setup::ServiceMissing,
            EntryFailure::ServiceMissing,
        ),
        (
            Service::Older,
            Setup::ServiceOutdated,
            EntryFailure::ServiceOutdated,
        ),
    ] {
        let (_dir, app) = app(service, HostPlatform::Windows, setup).await;
        let open = Request::Open {
            version: PROTOCOL.agree(PROTOCOL).unwrap(),
            name: "Laptop".into(),
        };
        assert_eq!(
            ask(&app, Access::Direct, open).await,
            Reply::Refused(Refusal::Entry(failure))
        );
    }
}

#[tokio::test]
async fn inside_wsl_the_viewer_is_sent_to_the_windows_computer() {
    let (_dir, app) = crate::relay::tests::test_app();
    let computer = "Office".to_owned();
    assert_eq!(
        ask(&app, Access::Direct, hello()).await,
        Reply::Refused(Refusal::Entry(EntryFailure::OnWindows {
            computer: computer.clone()
        }))
    );
    let answer = call(
        &app,
        None,
        "GET",
        "/state?desktop_approval=true",
        Body::empty(),
    )
    .await;
    let state: State = serde_json::from_slice(&answer.bytes).unwrap();
    assert_eq!(state.desktop, Support::Unsupported);
    assert_eq!(state.desktop_place, Place::OnWindows { computer });
}

#[tokio::test]
async fn a_largest_clipboard_image_fits_and_anything_larger_is_turned_away() {
    let (_dir, app) = crate::relay::tests::test_app();
    for (size, expected) in [
        (BODY_LIMIT, StatusCode::OK),
        (BODY_LIMIT + 1, StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let answer = call(
            &app,
            Some(Access::Direct),
            "POST",
            SESSION_PATH,
            vec![0; size].into(),
        )
        .await;
        assert_eq!(answer.status, expected);
    }
}
