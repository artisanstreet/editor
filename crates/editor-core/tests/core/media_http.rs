use editor_core::{media_http, runtime::runtime};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use test_support::wait::within;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn serve(listener: tokio::net::TcpListener, accepted: Arc<AtomicUsize>) {
    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        accepted.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(async move {
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let Ok(read) = socket.read(&mut buffer).await else {
                    return;
                };
                if read == 0 {
                    return;
                }
                request.extend_from_slice(&buffer[..read]);
                while let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                    request.drain(..end + 4);
                    let reply = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
                    if socket.write_all(reply).await.is_err() {
                        return;
                    }
                }
            }
        });
    }
}

#[test]
fn consecutive_media_loads_share_one_connection() {
    let accepted = Arc::new(AtomicUsize::new(0));
    let address = runtime().block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a local media server");
        let address = listener.local_addr().expect("address");
        runtime().spawn(serve(listener, Arc::clone(&accepted)));
        address
    });
    let url = format!("http://{address}/image.png");
    let http =
        media_http::MediaHttpClient::new(test_support::editor::media::LoopbackStubs(vec![address]));
    for _ in 0..3 {
        let response = runtime().block_on(within(
            "the media response",
            Duration::from_secs(10),
            http.get(&url, false),
        ));
        let editor_core::media::MediaData::Bytes(bytes) = response.expect("the media loads").body
        else {
            panic!("a two-byte response should be immediately available");
        };
        assert_eq!(bytes.as_ref(), b"ok");
    }
    assert_eq!(accepted.load(Ordering::SeqCst), 1);
}

#[test]
fn a_large_download_keeps_the_last_pixels_on_disk_until_the_preview_closes() {
    use std::io::{Read as _, Seek as _, SeekFrom};
    runtime().block_on(within(
        "downloading a large bitmap",
        Duration::from_secs(120),
        async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let http =
                media_http::MediaHttpClient::new(test_support::editor::media::LoopbackStubs(vec![
                    address,
                ]));
            let fetch = http.get(&format!("http://{address}/photo.bmp"), true);
            let offset = 128 * 1024 * 1024_u64;
            let serve = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 512];
                assert_ne!(socket.read(&mut request).await.unwrap(), 0);
                let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", offset + 4);
                socket.write_all(header.as_bytes()).await.unwrap();
                let chunk = vec![7; 64 * 1024];
                for _ in 0..offset / chunk.len() as u64 {
                    socket.write_all(&chunk).await.unwrap();
                }
                socket.write_all(&[255, 63, 17, 0]).await.unwrap();
            };
            let (response, ()) = tokio::join!(fetch, serve);
            let editor_core::media::MediaData::File(file) = response.unwrap().body else {
                panic!("the preview should not hold the entire original in memory");
            };
            let path = file.path().to_owned();
            let mut input = file.reopen().unwrap();
            let mut pixels = [0; 4];
            input.read_exact(&mut pixels).unwrap();
            assert_eq!(pixels, [7; 4]);
            input.seek(SeekFrom::Start(offset)).unwrap();
            input.read_exact(&mut pixels).unwrap();
            assert_eq!(pixels, [255, 63, 17, 0]);
            drop(input);
            drop(file);
            assert!(!path.try_exists().unwrap());
        },
    ));
}

#[test]
fn leaving_a_preview_closes_the_unfinished_http_response() {
    runtime().block_on(within(
        "cancelling an unfinished preview",
        Duration::from_secs(10),
        async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let http =
                media_http::MediaHttpClient::new(test_support::editor::media::LoopbackStubs(vec![
                    address,
                ]));
            let fetch = http.get(&format!("http://{address}/photo.bmp"), true);
            let serve = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 512];
                assert_ne!(socket.read(&mut request).await.unwrap(), 0);
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 16777216\r\n\r\n")
                    .await
                    .unwrap();
                let chunk = vec![7; 64 * 1024];
                for _ in 0..128 {
                    socket.write_all(&chunk).await.unwrap();
                }
                socket
            };
            let mut socket = tokio::select! {
                response = fetch => panic!("the response ended early: {:?}", response.err()),
                socket = serve => socket,
            };
            if let Err(error) = socket.read_to_end(&mut Vec::new()).await {
                assert!(matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ));
            }
        },
    ));
}

#[test]
fn the_first_video_bytes_reach_the_player_while_the_server_is_still_sending() {
    runtime().block_on(within(
        "streaming the recording",
        Duration::from_secs(10),
        async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let http =
                media_http::MediaHttpClient::new(test_support::editor::media::LoopbackStubs(vec![
                    address,
                ]));
            let (mut input, output) = tokio::io::duplex(128);
            let fetch = http.download(&format!("http://{address}/recording.mp4"), output);
            let serve = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut bytes = [0; 512];
                assert_ne!(socket.read(&mut bytes).await.unwrap(), 0);
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 8\r\n\r\nhead")
                    .await
                    .unwrap();
                let mut head = [0; 4];
                input.read_exact(&mut head).await.unwrap();
                assert_eq!(&head, b"head");
                socket.write_all(b"tail").await.unwrap();
                let mut tail = Vec::new();
                input.read_to_end(&mut tail).await.unwrap();
                assert_eq!(&tail, b"tail");
            };
            let (status, ()) = tokio::join!(fetch, serve);
            assert!(status.unwrap().is_success());
        },
    ));
}

#[test]
fn a_reply_image_never_reaches_this_machine_or_its_network() {
    let accepted = Arc::new(AtomicUsize::new(0));
    let port = runtime().block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a local service");
        let port = listener.local_addr().expect("address").port();
        runtime().spawn(serve(listener, Arc::clone(&accepted)));
        port
    });
    for url in [
        format!("http://127.0.0.1:{port}/admin.png"),
        format!("http://localhost:{port}/admin.png"),
        format!("http://[::ffff:127.0.0.1]:{port}/admin.png"),
        "http://192.168.1.1/reboot.png".to_owned(),
        "http://10.0.0.1/status.png".to_owned(),
        format!("http://[64:ff9b::127.0.0.1]:{port}/admin.png"),
        "http://[64:ff9b::c0a8:101]/reboot.png".to_owned(),
        "http://[64:ff9b:1::a00:1]/status.png".to_owned(),
        "http://[2002:c0a8:101::1]/reboot.png".to_owned(),
        format!("http://[2002:7f00:1::]:{port}/admin.png"),
        format!("http://[::127.0.0.1]:{port}/admin.png"),
        "http://[::c0a8:101]/reboot.png".to_owned(),
        format!("http://[::ffff:0:127.0.0.1]:{port}/admin.png"),
        "http://[::ffff:0:a00:1]/status.png".to_owned(),
        "http://[2001:0:4136:e378:8000:63bf:3fff:fdd2]/reboot.png".to_owned(),
        "http://[2001:0:c0a8:101:0:f227:3f57:fefe]/reboot.png".to_owned(),
    ] {
        let result = runtime().block_on(within(
            "the refusal",
            Duration::from_secs(10),
            media_http::client().get(&url, true),
        ));
        assert!(
            matches!(result, Err(media_http::MediaFetchError::NotPublic { .. })),
            "{url} is refused before any request"
        );
    }
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        0,
        "a local service received a request from a reply image"
    );
}
