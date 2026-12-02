use editor_core::delivery::OwnedDelivery;
use editor_core::runtime::runtime;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn a_drained_delivery_does_not_wake_the_window_again_when_rebound() {
    let mut delivery = OwnedDelivery::<u32>::new(NonZeroUsize::MIN);
    let sender = delivery.sender();
    runtime().block_on(sender.offer(7));
    assert_eq!(delivery.drain(), vec![7]);
    let rebound = Arc::new(AtomicUsize::new(0));
    for _ in 0..3 {
        let count = Arc::clone(&rebound);
        delivery.mailbox().set_waker(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
    }
    assert_eq!(rebound.load(Ordering::SeqCst), 0);
    runtime().block_on(sender.offer(8));
    assert_eq!(rebound.load(Ordering::SeqCst), 1);
    assert_eq!(delivery.drain(), vec![8]);
}

#[test]
fn a_burst_larger_than_the_delivery_arrives_in_full_through_its_wakes() {
    let mut delivery = OwnedDelivery::<u32>::new(NonZeroUsize::new(2).expect("two is nonzero"));
    let (woke, wakes) = std::sync::mpsc::channel();
    delivery
        .mailbox()
        .set_waker(Arc::new(move || match woke.send(()) {
            Ok(()) | Err(std::sync::mpsc::SendError(())) => {}
        }));
    for message in 0..5 {
        let sender = delivery.sender();
        runtime().spawn(async move { sender.offer(message).await });
    }
    let mut received = Vec::new();
    while received.len() < 5 {
        wakes
            .recv_timeout(test_support::wait::LIVENESS)
            .expect("every admitted message wakes the window");
        received.extend(delivery.drain());
    }
    received.sort_unstable();
    assert_eq!(received, vec![0, 1, 2, 3, 4]);
}
