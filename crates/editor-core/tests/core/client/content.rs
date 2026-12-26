use artisan_api::{
    ApiError, CONTENT_RANGE_BYTES, ContentQuery, ContentRange, ContentRef, Failure,
    RESOURCE_RANGE_BYTES, ResourceFailure,
};
use axum::{
    Json, Router,
    extract::Query,
    http::StatusCode,
    response::{IntoResponse as _, Response},
    routing::get,
};
use editor_core::runtime::runtime;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use test_support::editor::forge::TlsServer;
use test_support::wait::{LIVENESS, within};
use tokio::sync::Notify;

#[derive(Clone)]
enum Server {
    Current,
    Legacy,
    CutSecondResponse,
    SlowFirstPage(Arc<Notify>),
}

fn paused_clock() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("build a paused transfer clock")
}

fn serve(text: &str, server: Server) -> (TlsServer, Arc<AtomicUsize>) {
    let id = ContentRef::from_text(text).id;
    let body = Arc::<str>::from(text);
    let requests = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&requests);
    let path = format!("/content/{id}");
    let route = get(move |Query(query): Query<ContentQuery>| {
        let id = id.clone();
        let body = Arc::clone(&body);
        let server = server.clone();
        let request = count.fetch_add(1, Ordering::SeqCst) + 1;
        async move {
            let limit = query
                .limit
                .expect("a transfer requests an explicit page size");
            if request == 1
                && let Server::SlowFirstPage(release) = &server
            {
                within("the first page", LIVENESS, release.notified()).await;
            }
            if matches!(server, Server::Legacy) && limit > CONTENT_RANGE_BYTES {
                let failure = Failure::Resource(ResourceFailure::InvalidContent { content: id });
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiError::new(failure, "invalid range".into())),
                )
                    .into_response();
            }
            if matches!(server, Server::CutSecondResponse) && request == 2 {
                return Response::new(axum::body::Body::from_stream(futures::stream::iter([
                    Ok(axum::body::Bytes::from_static(b"{")),
                    Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset)),
                ])));
            }
            let start = usize::try_from(query.offset).expect("the offset fits in the test body");
            let end = body.floor_char_boundary(start + limit as usize);
            Json(ContentRange {
                id,
                start: query.offset,
                end: end as u64,
                total: body.len() as u64,
                text: body
                    .get(start..end)
                    .expect("a contiguous UTF-8 page")
                    .to_owned(),
            })
            .into_response()
        }
    });
    (
        runtime().block_on(TlsServer::serve(Router::new().route(&path, route))),
        requests,
    )
}

#[test]
fn bulk_copy_spans_split_characters_and_the_last_partial_line() {
    let text = format!("x{}\nlast line", "🌄".repeat(RESOURCE_RANGE_BYTES / 4));
    let source = ContentRef::from_text(&text);
    let (server, requests) = serve(&text, Server::Current);
    let copy = paused_clock()
        .block_on(server.client().copy_content(&source))
        .unwrap();
    assert!(
        copy == text,
        "all characters and the tail reach the clipboard"
    );
    assert_eq!(requests.load(Ordering::SeqCst), 4);
}

#[test]
fn escaped_content_uses_smaller_pages_to_bound_response_memory() {
    let text = "\0".repeat(RESOURCE_RANGE_BYTES);
    let source = ContentRef::from_text(&text);
    let (server, requests) = serve(&text, Server::Current);
    let copy = paused_clock()
        .block_on(server.client().copy_content(&source))
        .unwrap();
    assert!(copy == text, "all escaped bytes reach the clipboard");
    assert_eq!(requests.load(Ordering::SeqCst), 14);
}

#[test]
fn older_forge_only_needs_to_reject_a_bulk_read_once() {
    let text = format!("{}λ", "a".repeat(4 * CONTENT_RANGE_BYTES as usize));
    let source = ContentRef::from_text(&text);
    let (server, requests) = serve(&text, Server::Legacy);
    let copy = paused_clock()
        .block_on(server.client().copy_content(&source))
        .unwrap();
    assert!(copy == text, "all legacy pages reach the clipboard");
    assert_eq!(requests.load(Ordering::SeqCst), 6);
}

#[test]
fn a_cut_in_the_second_page_keeps_the_existing_file_until_a_complete_retry() {
    let text = format!("{}λ", "a".repeat(RESOURCE_RANGE_BYTES));
    let source = ContentRef::from_text(&text);
    let (server, requests) = serve(&text, Server::CutSecondResponse);
    let client = server.client();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("export.txt");
    std::fs::write(&path, "original").unwrap();
    let clock = paused_clock();
    let export = || clock.block_on(client.export_content(&source, path.clone()));
    export().expect_err("a dropped connection cannot finish an export");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original");
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    export().unwrap();
    assert!(
        std::fs::read_to_string(&path).unwrap() == text,
        "the retry replaces the whole file"
    );
    assert_eq!(requests.load(Ordering::SeqCst), 6);
}

#[test]
fn a_slow_first_page_keeps_the_remaining_requests_within_the_deadline() {
    let text = "a".repeat(16 * CONTENT_RANGE_BYTES as usize);
    let source = ContentRef::from_text(&text);
    let release = Arc::new(Notify::new());
    let (server, requests) = serve(&text, Server::SlowFirstPage(Arc::clone(&release)));
    let client = server.client();
    let copy = paused_clock().block_on(async {
        let (result, ()) = tokio::join!(biased; client.copy_content(&source), async {
            tokio::time::advance(std::time::Duration::from_secs(3)).await;
            release.notify_one();
        });
        result.unwrap()
    });
    assert!(
        copy == text,
        "the slow connection still delivers every byte"
    );
    assert_eq!(requests.load(Ordering::SeqCst), 3);
}
