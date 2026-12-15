use artisan_api::{
    ApiError, Failure, ImageSize, Limited, RESOURCE_RANGE_BYTES, ResourceFailure, ResourceRange,
    ResourceVersion, ThreadId,
};
use axum::{
    Json, Router,
    extract::Query,
    http::StatusCode,
    response::{IntoResponse as _, Response},
    routing::get,
};
use editor_core::client::CallFailure;
use editor_core::runtime::runtime;
use test_support::editor::forge::TlsServer;

#[derive(serde::Deserialize)]
struct Request {
    path: String,
    from_home: bool,
    item: String,
    edge: Option<u32>,
    offset: Option<u64>,
}

async fn serve(Query(request): Query<Request>) -> Response {
    let size = RESOURCE_RANGE_BYTES as u64 + 4;
    if !request.from_home || request.item != "reply" {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(start) = request.offset else {
        if request.edge.is_none() && request.path != "recording.mp4" {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let failure = Failure::Resource(ResourceFailure::TooLarge {
            subject: Limited::File,
            actual: Some(size),
            limit: RESOURCE_RANGE_BYTES as u64,
        });
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(failure, "use ranges".into())),
        )
            .into_response();
    };
    if request.edge.is_some() || ![0, RESOURCE_RANGE_BYTES as u64].contains(&start) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut page = ResourceRange {
        version: ResourceVersion { size, revision: 1 },
        start,
        bytes: if start == 0 {
            vec![1; RESOURCE_RANGE_BYTES]
        } else {
            b"tail".to_vec()
        },
    };
    match request.path.as_str() {
        "changed" if start > 0 => page.version.revision += 1,
        "repeated" if start > 0 => page.start = 0,
        "stalled" => page.bytes.clear(),
        "incomplete" if start > 0 => page.bytes.truncate(2),
        _ => {}
    }
    Json(page).into_response()
}

#[test]
fn closing_video_while_the_first_page_is_being_written_cancels_the_rest() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use test_support::wait::{LIVENESS, within};
    use tokio::io::AsyncReadExt as _;

    let pages = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&pages);
    let route = get(move |request: Query<Request>| {
        if request.offset.is_some() {
            count.fetch_add(1, Ordering::SeqCst);
        }
        serve(request)
    });
    let server = runtime().block_on(TlsServer::serve(
        Router::new().route("/threads/{id}/resource", route),
    ));
    let client = server.client();
    let thread = ThreadId::from("thread");
    runtime().block_on(within("the first bytes of the video", LIVENESS, async {
        let (mut output, mut input) = tokio::io::duplex(64);
        tokio::select! {
            result = client.resource_into(&thread, "recording.mp4", true, Some("reply"), &mut output) => {
                panic!("finished before the file could accept a page: {result:?}");
            }
            byte = input.read_u8() => assert_eq!(byte.unwrap(), 1),
        }
    }));
    assert_eq!(pages.load(Ordering::SeqCst), 1);
    let mut saved = Vec::new();
    runtime()
        .block_on(client.resource_into(&thread, "recording.mp4", true, Some("reply"), &mut saved))
        .unwrap();
    assert_eq!(&saved[RESOURCE_RANGE_BYTES..], b"tail");
    assert_eq!(pages.load(Ordering::SeqCst), 3);
}

#[test]
fn a_preview_spans_resource_pages_without_holding_the_file_in_memory() {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let server = runtime().block_on(TlsServer::serve(
        Router::new().route("/threads/{id}/resource", get(serve)),
    ));
    let read = |path: &str| {
        runtime().block_on(server.client().resource_preview(
            &ThreadId::from("thread"),
            path,
            true,
            Some("reply"),
            ImageSize::requested(Some(1000)),
        ))
    };
    let editor_core::media::MediaData::File(file) = read("a picture.bmp").unwrap() else {
        panic!("a paged preview should be readable from disk");
    };
    let mut input = file.reopen().unwrap();
    input
        .seek(SeekFrom::Start(RESOURCE_RANGE_BYTES as u64 - 2))
        .unwrap();
    let mut boundary = [0; 6];
    input.read_exact(&mut boundary).unwrap();
    assert_eq!(&boundary, b"\x01\x01tail");
    assert!(matches!(
        *read("changed").unwrap_err().failure,
        CallFailure::Inconsistent { .. }
    ));
}

#[test]
fn preview_reassembles_the_original_from_the_same_reply_and_rejects_torn_files() {
    let server = runtime().block_on(TlsServer::serve(
        Router::new().route("/threads/{id}/resource", get(serve)),
    ));
    let client = server.client();
    let read = |path: &str| {
        runtime().block_on(client.resource(
            &ThreadId::from("thread"),
            path,
            true,
            Some("reply"),
            ImageSize::requested(Some(1000)),
        ))
    };
    let bytes = read("a picture.bmp").unwrap();
    assert!(bytes[..RESOURCE_RANGE_BYTES].iter().all(|&byte| byte == 1));
    assert_eq!(&bytes[RESOURCE_RANGE_BYTES..], b"tail");
    for path in ["changed", "repeated", "stalled", "incomplete"] {
        let error = read(path).unwrap_err();
        assert!(
            matches!(*error.failure, CallFailure::Inconsistent { .. }),
            "{path}: {error:?}"
        );
    }
}
