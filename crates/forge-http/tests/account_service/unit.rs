use super::*;

#[tokio::test]
async fn a_second_forge_on_the_computer_listens_on_the_fallback_port() {
    let (first, _) = bind_direct(0).await.unwrap();
    let taken = first.local_addr().unwrap().port();
    let (reserved, _) = bind_direct(0).await.unwrap();
    let free = reserved.local_addr().unwrap().port();
    drop(reserved);

    let second = bind_first_free(taken, free).await.unwrap();

    assert_eq!(second.selection, DirectPort::Fallback);
    assert_eq!(second.listener.local_addr().unwrap().port(), free);
}
