use artisan_api::{Event, ThreadId};
use axum::http::StatusCode;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::{HeldRequest, empty_state};

fn thread(id: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "project_id": "project",
        "title": id,
        "config": {"engine": "claude"},
        "activity_seq": 5,
        "read_seq": 0,
        "seq": 3,
        "created_at": 0,
        "updated_at": 0,
        "archived": false,
    })
}

fn read_thread(id: &str) -> serde_json::Value {
    let mut updated = thread(id);
    updated["seq"] = serde_json::json!(4);
    updated["read_seq"] = serde_json::json!(5);
    updated
}

fn forge() -> StubbedHost {
    StubbedHost::start(empty_state(), axum::Router::new())
}

fn has_thread(stubbed: &StubbedHost, id: &str) -> bool {
    stubbed.host().threads.contains_key(&ThreadId(id.into()))
}

fn read(stubbed: &mut StubbedHost, id: &str) {
    let thread_id = ThreadId(id.into());
    stubbed.host_mut().observe_thread(Some(thread_id.clone()));
    stubbed.forge.publish(Event::Thread {
        thread: serde_json::from_value(thread(id)).expect("thread"),
    });
    stubbed.settle("the observed thread arrives", |core, host| {
        core.host(host)
            .is_some_and(|data| data.threads.contains_key(&thread_id))
    });
    stubbed.host_mut().acknowledge_read(&thread_id, 5);
}

fn acknowledgement(stubbed: &mut StubbedHost, id: &str) -> HeldRequest {
    stubbed.take("PATCH", &format!("/threads/{id}"))
}

fn delete(stubbed: &mut StubbedHost, id: &str) {
    stubbed.forge.publish(Event::ThreadRemoved {
        thread_id: ThreadId(id.into()),
    });
    stubbed.settle("the deletion applies", |core, host| {
        core.host(host)
            .is_some_and(|data| !data.threads.contains_key(&ThreadId(id.into())))
    });
}

fn queue_fifth() -> (StubbedHost, [HeldRequest; 3], HeldRequest) {
    let mut forge = forge();
    let others = ["one", "two", "three"].map(|id| {
        read(&mut forge, id);
        acknowledgement(&mut forge, id)
    });
    read(&mut forge, "gone");
    let gone = acknowledgement(&mut forge, "gone");
    read(&mut forge, "kept");
    forge.apply_published();
    assert!(
        forge.forge.try_take("PATCH", "/threads/kept").is_none(),
        "the fifth read waits while all four acknowledgements are in flight"
    );
    (forge, others, gone)
}

#[test]
fn a_refusal_releases_a_slot_for_a_queued_read() {
    let (mut forge, _others, gone) = queue_fifth();
    gone.fail(StatusCode::NOT_FOUND, "not_found", "no such thread");
    acknowledgement(&mut forge, "kept").respond(read_thread("kept"));
}

#[test]
fn deleting_a_thread_releases_a_slot_for_a_queued_read() {
    let (mut forge, _others, _gone) = queue_fifth();
    delete(&mut forge, "gone");
    acknowledgement(&mut forge, "kept").respond(read_thread("kept"));
}

#[test]
fn a_read_acknowledgement_answered_after_a_delete_keeps_the_thread_deleted() {
    let mut forge = forge();
    read(&mut forge, "held");
    let held = acknowledgement(&mut forge, "held");
    delete(&mut forge, "held");
    held.respond(read_thread("held"));
    read(&mut forge, "kept");
    acknowledgement(&mut forge, "kept").respond(read_thread("kept"));
    forge.settle("the later acknowledgement settles", |core, host| {
        core.host(host)
            .and_then(|data| data.threads.get(&ThreadId("kept".into())))
            .is_some_and(|thread| thread.seq == 4)
    });
    assert!(
        !has_thread(&forge, "held"),
        "a late acknowledgement does not bring the deleted thread back"
    );
}

fn unread(stubbed: &StubbedHost, id: &str) -> bool {
    stubbed
        .host()
        .threads
        .get(&ThreadId(id.into()))
        .is_some_and(artisan_api::Thread::is_unread)
}

#[test]
fn a_read_thread_shows_read_at_once_and_unread_again_when_forge_refuses() {
    let mut forge = forge();
    read(&mut forge, "chat");
    assert!(
        !unread(&forge, "chat"),
        "the thread shows read before Forge answers"
    );
    acknowledgement(&mut forge, "chat").fail(StatusCode::NOT_FOUND, "not_found", "no such thread");
    forge.settle("the refused acknowledgement rolls back", |core, host| {
        core.host(host)
            .and_then(|data| data.threads.get(&ThreadId("chat".into())))
            .is_some_and(artisan_api::Thread::is_unread)
    });
}

#[test]
fn a_transiently_failed_read_can_be_retried_without_leaving_the_thread() {
    let mut forge = forge();
    read(&mut forge, "chat");
    for _ in 0..5 {
        acknowledgement(&mut forge, "chat").fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "database busy",
        );
    }
    forge.settle("the failed read rolls back", |core, host| {
        core.host(host)
            .is_some_and(|data| !data.has_requests_in_flight())
            && core
                .host(host)
                .and_then(|data| data.threads.get(&ThreadId("chat".into())))
                .is_some_and(artisan_api::Thread::is_unread)
    });
    forge
        .host_mut()
        .acknowledge_read(&ThreadId("chat".into()), 5);
    acknowledgement(&mut forge, "chat").respond(read_thread("chat"));
    forge.settle("the retried read settles", |core, host| {
        core.host(host)
            .and_then(|data| data.threads.get(&ThreadId("chat".into())))
            .is_some_and(|thread| !thread.is_unread() && thread.seq == 4)
    });
}
