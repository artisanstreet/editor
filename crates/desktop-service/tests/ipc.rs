use desktop_service::ipc::{
    HandshakeError, PICTURE_LIMIT, ReceiveError, Ticket, accept_link, open_link, receive_bytes,
    send_bytes,
};
use tokio::io::{AsyncWriteExt as _, duplex};

#[tokio::test]
async fn forge_and_the_helper_each_prove_they_hold_the_ticket() {
    let ticket = Ticket::issue().expect("randomness");
    let (mut forge, mut helper) = duplex(4096);
    let (opened, accepted) = tokio::join!(
        open_link(&mut forge, &ticket),
        accept_link(&mut helper, &ticket)
    );
    opened.expect("the helper holds the ticket");
    accepted.expect("Forge holds the ticket");

    let other = Ticket::issue().expect("randomness");
    let (mut forge, mut helper) = duplex(4096);
    let accept = tokio::spawn(async move { accept_link(&mut helper, &other).await });
    assert!(matches!(
        open_link(&mut forge, &ticket).await,
        Err(HandshakeError::Ticket)
    ));
    drop(forge);
    assert!(accept.await.expect("finishes").is_err());
}

#[tokio::test]
async fn a_length_above_the_limit_is_refused_before_reading_it() {
    let (mut sender, mut receiver) = duplex(64);
    sender
        .write_all(&u32::MAX.to_le_bytes())
        .await
        .expect("writes");
    assert!(matches!(
        receive_bytes(&mut receiver, PICTURE_LIMIT).await,
        Err(ReceiveError::TooLong { .. })
    ));
    let (mut sender, mut receiver) = duplex(64);
    send_bytes(&mut sender, b"four", 4).await.expect("fits");
    assert_eq!(
        receive_bytes(&mut receiver, 4).await.expect("arrives"),
        b"four"
    );
    drop(sender);
    assert!(matches!(
        receive_bytes(&mut receiver, 4).await,
        Err(ReceiveError::Closed)
    ));
}
