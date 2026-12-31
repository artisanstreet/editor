use super::{Active, BOARD, PROFILE, Profile, Wake, notification, queued, wake};
use artisan_api::Event;
use forge_store::Store;

#[tokio::test]
async fn scheduling_covers_only_board_changes_committed_before_the_read() {
    let dir = tempfile::tempdir().expect("create a temporary directory");
    let store = Store::open(dir.path()).expect("open Forge");
    let feed = store.subscribe_only(|event| wake(event, true) != Wake::Skip);
    let since = store.head();
    store
        .set_setting(PROFILE.into(), serde_json::json!({"paused": true}))
        .await
        .expect("pause the Daemon");
    store
        .update_daemon(|board| board.cursor += 1)
        .await
        .expect("advance the cursor");
    let active = Active {
        since,
        profile: Profile::default(),
        observed: since,
        scheduled_through: store.head(),
    };
    let board = store.daemon_board().await.expect("read the current board");
    assert_eq!(board.cursor, 1);
    let profile = feed.try_recv().expect("receive a profile change");
    assert_eq!(notification(&profile, Some(&active)), Wake::Reload);
    let saved = feed.try_recv().expect("receive the saved board");
    assert_eq!(notification(&saved, Some(&active)), Wake::Skip);

    store
        .update_daemon(|board| board.cursor += 1)
        .await
        .expect("advance past the schedule read");
    assert_eq!(queued(&feed, Some(&active), Wake::Skip), Wake::Schedule);

    store.publish_live(Event::Setting {
        key: BOARD.into(),
        value: serde_json::to_value(board).expect("encode the live board"),
    });
    assert_eq!(queued(&feed, Some(&active), Wake::Skip), Wake::Schedule);
}
