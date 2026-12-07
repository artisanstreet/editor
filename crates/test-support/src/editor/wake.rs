use aqua::mailbox::Mailbox;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const REBINDS: usize = 3;

pub fn rebinding_wakes(mailbox: &Mailbox<()>) -> usize {
    let wakes = Arc::new(AtomicUsize::new(0));
    for _ in 0..REBINDS {
        let count = Arc::clone(&wakes);
        mailbox.set_waker(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
    }
    wakes.load(Ordering::SeqCst)
}
