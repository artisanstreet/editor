use super::{Catalog, HeaderMap, Method, State, StatusCode, Uri, Volume, header, request};
use crate::transport::Client;
use std::{
    io,
    sync::{Arc, Mutex},
};
use tokio::runtime::Builder;

#[test]
fn the_mount_only_answers_scoped_lookups_on_its_own_host() {
    let client = Client::from_streams(io::empty(), io::sink()).unwrap();
    let volume = Volume {
        catalog: Arc::new(Mutex::new(Catalog::new(client, "Windows PC".to_owned()))),
        prefix: "/token".to_owned(),
        host: "127.0.0.1:8033".to_owned(),
    };
    let runtime = Builder::new_current_thread().build().unwrap();
    for (method, path, host, depth, expected) in [
        (
            "PROPFIND",
            "/token/",
            "127.0.0.1:8033",
            "0",
            StatusCode::MULTI_STATUS,
        ),
        (
            "PROPFIND",
            "/token/",
            "other.local",
            "0",
            StatusCode::NOT_FOUND,
        ),
        (
            "PROPFIND",
            "/token2/",
            "127.0.0.1:8033",
            "0",
            StatusCode::NOT_FOUND,
        ),
        (
            "PROPFIND",
            "/token/%2e%2e/",
            "127.0.0.1:8033",
            "0",
            StatusCode::BAD_REQUEST,
        ),
        (
            "PROPFIND",
            "/token/A%2fb/",
            "127.0.0.1:8033",
            "0",
            StatusCode::BAD_REQUEST,
        ),
        (
            "PROPFIND",
            "/token/",
            "127.0.0.1:8033",
            "infinity",
            StatusCode::FORBIDDEN,
        ),
        (
            "MKCOL",
            "/token/project/",
            "127.0.0.1:8033",
            "0",
            StatusCode::METHOD_NOT_ALLOWED,
        ),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, host.parse().unwrap());
        headers.insert("depth", depth.parse().unwrap());
        let response = runtime.block_on(request(
            State(volume.clone()),
            Method::from_bytes(method.as_bytes()).unwrap(),
            Uri::from_static(path),
            headers,
        ));
        let status = match response {
            Ok(reply) => reply.status(),
            Err(error) => error,
        };
        assert_eq!(
            status, expected,
            "{method} {path} with host {host} and depth {depth}"
        );
    }
}
