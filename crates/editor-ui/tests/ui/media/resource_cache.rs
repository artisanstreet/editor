use super::*;
use std::sync::atomic::AtomicUsize;

struct Image;
impl ResourceLoader for Image {
    type Source = String;
    type Output = Arc<[u8]>;
}
struct Audio;
impl ResourceLoader for Audio {
    type Source = String;
    type Output = Arc<[u8]>;
}

#[derive(Clone, Default)]
struct Count(Arc<AtomicUsize>);

impl Count {
    fn wake(&self) -> aqua::mailbox::Wake {
        let count = Arc::clone(&self.0);
        Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })
    }
    fn release(&self) -> impl FnOnce(Arc<[u8]>) + Send + 'static {
        let count = Arc::clone(&self.0);
        move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn get(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn start<L: ResourceLoader<Source = String>>(
    cache: &Arc<ResourceCache>,
    owner: &Arc<[u64]>,
    key: &str,
    waiter: u64,
    wake: &Count,
) -> LoadTicket<L> {
    match cache.load::<L>(owner, &key.to_owned(), waiter, wake.wake()) {
        Load::Start(ticket) => ticket,
        Load::Ready(_) | Load::Pending => panic!("{key} should start loading"),
    }
}

fn live(cache: &ResourceCache) -> (usize, usize) {
    let state = cache.state();
    (
        state.entries.len(),
        state.entries.iter().filter(|entry| entry.pending()).count(),
    )
}

#[test]
fn shared_completion_notifies_waiters_and_lasts_until_last_owner() {
    let cache = ResourceCache::new();
    let first: Arc<[u64]> = Arc::from([10, 1]);
    let second: Arc<[u64]> = Arc::from([20, 2]);
    let first_wake = Count::default();
    let second_wake = Count::default();
    let released = Count::default();
    let ticket = start::<Image>(&cache, &first, "same", 1, &first_wake);
    assert!(matches!(
        cache.load::<Image>(&second, &"same".into(), 2, second_wake.wake()),
        Load::Pending
    ));
    cache.retain_owners(&[vec![20]]);
    let payload: Arc<[u8]> = Arc::from([1, 2, 3]);
    assert!(ticket.publish(Arc::clone(&payload), released.release()));
    assert_eq!((first_wake.get(), second_wake.get()), (1, 1));
    let Load::Ready(actual) = cache.load::<Image>(&second, &"same".into(), 2, second_wake.wake())
    else {
        panic!("the shared result is ready")
    };
    assert!(Arc::ptr_eq(&payload, &actual));
    drop(actual);
    assert!(matches!(
        cache.load::<Audio>(&second, &"same".into(), 2, second_wake.wake()),
        Load::Start(_)
    ));
    cache.retain_owners(&[]);
    assert_eq!(released.get(), 1);
    assert_eq!(live(&cache), (0, 0));
    assert_eq!(Arc::strong_count(&payload), 1);
    cache.close();
    assert_eq!(released.get(), 1);
}

#[test]
fn all_mounted_sources_can_wait_on_io_without_reissuing_loads() {
    let cache = ResourceCache::new();
    let owner: Arc<[u64]> = Arc::from([3]);
    let wake = Count::default();
    let leases: Vec<_> = (0..48).map(|index| cache.lease::<Image>(index)).collect();
    let tickets: Vec<_> = (0..48)
        .map(|index| start::<Image>(&cache, &owner, &index.to_string(), index, &wake))
        .collect();
    assert_eq!(live(&cache), (48, 48));
    let payload: Arc<[u8]> = Arc::from([1]);
    for ticket in tickets.into_iter().rev() {
        assert!(ticket.publish(Arc::clone(&payload), drop));
    }
    assert_eq!(wake.get(), 48);
    assert_eq!(Arc::strong_count(&payload), 49);
    drop(leases);
    assert_eq!(Arc::strong_count(&payload), 1);
    assert_eq!(live(&cache), (0, 0));
}

#[test]
fn removing_an_unfinished_load_wakes_its_waiters_so_they_can_retry() {
    let cache = ResourceCache::new();
    let owner: Arc<[u64]> = Arc::from([1]);
    let first = Count::default();
    let second = Count::default();
    let ticket = start::<Image>(&cache, &owner, "file", 1, &first);
    assert!(matches!(
        cache.load::<Image>(&owner, &"file".into(), 2, second.wake()),
        Load::Pending
    ));
    cache.forget::<Image>(&"file".into());
    assert_eq!((first.get(), second.get()), (1, 1));
    assert!(!ticket.current());
    assert!(matches!(
        cache.load::<Image>(&owner, &"file".into(), 2, second.wake()),
        Load::Start(_)
    ));
}

#[test]
fn forgotten_generation_cannot_overwrite_retried_result() {
    let cache = ResourceCache::new();
    let owner: Arc<[u64]> = Arc::from([1]);
    let count = Count::default();
    let old = start::<Image>(&cache, &owner, "file", 1, &count);
    cache.forget::<Image>(&"file".into());
    let current = start::<Image>(&cache, &owner, "file", 1, &count);
    let released = Count::default();
    assert!(!old.publish(Arc::from([1]), released.release()));
    assert!(current.publish(Arc::from([2]), drop));
    let Load::Ready(value) = cache.load::<Image>(&owner, &"file".into(), 1, count.wake()) else {
        panic!("the retried result is ready")
    };
    assert_eq!(&*value, &[2]);
    assert_eq!(released.get(), 1);
}

#[test]
fn ticket_cancel_aborts_only_its_pending_generation() {
    let cache = ResourceCache::new();
    let owner: Arc<[u64]> = Arc::from([1]);
    let count = Count::default();
    let runtime = runtime();
    let old = start::<Image>(&cache, &owner, "file", 1, &count);
    assert!(old.current());
    cache.forget::<Image>(&"file".into());
    assert!(!old.current());
    let current = start::<Image>(&cache, &owner, "file", 1, &count);
    let task = runtime.spawn(std::future::pending::<()>());
    assert!(current.attach(task.abort_handle()));
    assert!(!old.cancel());
    assert!(current.current());
    assert!(current.cancel());
    assert!(!current.current());
    assert!(!current.cancel());
    assert!(runtime.block_on(task).unwrap_err().is_cancelled());
    let retry = start::<Image>(&cache, &owner, "file", 1, &count);
    assert!(!current.cancel());
    assert!(retry.publish(Arc::from([2]), drop));
    assert!(matches!(
        cache.load::<Image>(&owner, &"file".into(), 1, count.wake()),
        Load::Ready(_)
    ));
}

#[test]
fn shared_results_stay_available_until_the_last_view_leaves() {
    let cache = ResourceCache::new();
    let owner: Arc<[u64]> = Arc::from([3]);
    let waiter = Count::default();
    let released = Count::default();
    let output: Arc<[u8]> = vec![1; 9 * 1024 * 1024].into();
    let ticket = start::<Image>(&cache, &owner, "huge", 1, &waiter);
    assert!(ticket.publish(Arc::clone(&output), released.release()));
    for id in [1, 2, 1] {
        let Load::Ready(result) = cache.load::<Image>(&owner, &"huge".into(), id, waiter.wake())
        else {
            panic!("the large result must be shared")
        };
        assert!(Arc::ptr_eq(&result, &output));
    }
    cache.withdraw::<Image>(&"huge".into(), 1);
    assert_eq!(live(&cache), (1, 0));
    cache.withdraw::<Image>(&"huge".into(), 2);
    assert_eq!(live(&cache), (0, 0));
    assert_eq!(released.get(), 1);
}

#[test]
fn closing_wakes_everyone_waiting_and_releases_every_result() {
    let cache = ResourceCache::new();
    let owner: Arc<[u64]> = Arc::from([3]);
    let pending = Count::default();
    let released = Count::default();
    let payload: Arc<[u8]> = Arc::from([0]);
    let ready = start::<Image>(&cache, &owner, "ready", 0, &Count::default());
    assert!(ready.publish(Arc::clone(&payload), released.release()));
    let tickets: Vec<_> = (1..=8)
        .map(|index| start::<Image>(&cache, &owner, &index.to_string(), index, &pending))
        .collect();
    cache.close();
    assert_eq!((pending.get(), released.get()), (8, 1));
    assert_eq!(Arc::strong_count(&payload), 1);
    assert_eq!(live(&cache), (0, 0));
    assert!(tickets.iter().all(|ticket| !ticket.current()));
}

#[test]
fn fetcher_retention_and_clear_operate_on_the_shared_thread_cache() {
    use crate::ui::media::source::{MediaFailure, MediaFetcher};
    let fetcher = MediaFetcher::new("thread", |_| {
        Box::pin(async {
            Err(crate::ui::media::source::MediaLoadError::Fetch(
                MediaFailure::Missing,
            ))
        })
    });
    let first = fetcher.clone().owned_by(&[1, 2], 1);
    let second = fetcher.clone().owned_by(&[3], 1);
    let key = "shared".to_owned();
    let count = Count::default();
    let released = Count::default();
    let Load::Start(ticket) = first
        .resources()
        .load::<Image>(first.owner(), &key, 1, count.wake())
    else {
        panic!("the first view starts the load")
    };
    assert!(matches!(
        second
            .resources()
            .load::<Image>(second.owner(), &key, 2, count.wake()),
        Load::Pending
    ));
    assert!(ticket.publish(Arc::from([9]), released.release()));
    fetcher.retain_resources(&[vec![3]]);
    assert_eq!(released.get(), 0);
    fetcher.close_resources();
    assert_eq!(released.get(), 1);
    assert!(matches!(
        second
            .resources()
            .load::<Image>(second.owner(), &key, 2, count.wake()),
        Load::Pending
    ));
}
