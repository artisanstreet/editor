use super::public_client;
use std::time::Duration;
use test_support::wait::within;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[tokio::test]
async fn a_download_can_outlive_the_read_timeout_but_a_stalled_body_is_cancelled() {
    within(
        "receiving a slow preview",
        Duration::from_secs(120),
        async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/preview.png", listener.local_addr().unwrap());
            let send = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 512];
                assert_ne!(socket.read(&mut request).await.unwrap(), 0);
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n")
                    .await
                    .unwrap();
                socket
            };
            let (response, mut socket) = tokio::join!(public_client().get(url).send(), send);
            let mut response = response.unwrap();
            for byte in [1, 2, 3] {
                let mut read = Box::pin(response.chunk());
                assert!(futures::poll!(&mut read).is_pending());
                tokio::time::pause();
                tokio::time::advance(Duration::from_secs(20)).await;
                tokio::time::resume();
                socket.write_all(&[byte]).await.unwrap();
                assert_eq!(read.await.unwrap().unwrap().as_ref(), &[byte]);
            }
            tokio::time::pause();
            let mut read = Box::pin(response.chunk());
            assert!(futures::poll!(&mut read).is_pending());
            tokio::time::advance(Duration::from_secs(31)).await;
            assert!(read.await.unwrap_err().is_timeout());
        },
    )
    .await;
}
