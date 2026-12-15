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
        if request.edge.is_none() {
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
