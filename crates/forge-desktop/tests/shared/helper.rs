use super::{ParticipantId, Viewers, watch};

#[tokio::test]
async fn a_capture_cannot_reopen_a_departed_viewer_or_overwrite_a_new_session() {
    let viewer = ParticipantId::new(1);
    let (count, reported) = watch::channel(0);
    let mut viewers = Viewers {
        canvases: std::collections::BTreeMap::new(),
        count,
    };
    let old = viewers.reserve(viewer);
    let mut pending = old.lock().await;
    viewers.forget(viewer);
    assert!(viewers.canvases.is_empty());
    assert_eq!(*reported.borrow(), 0);
    let replacement = viewers.reserve(viewer);
    *replacement.lock().await = Some("new");
    *pending = Some("old");
    drop(pending);
    assert_eq!(*reported.borrow(), 1);
    assert_eq!(*viewers.reserve(viewer).lock().await, Some("new"));
    viewers.forget(viewer);
    assert!(viewers.canvases.is_empty());
    assert_eq!(*reported.borrow(), 0);
}
