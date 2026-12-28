use super::transcript::{Reader, messages};
use artisan_api::{BlobHash, BlobRef, Event, Project, ProjectId};
use axum::http::StatusCode;
use std::time::Duration;
use test_support::editor::forge::HeldRequest;
use test_support::editor::shell::{Motion, window_id};
use test_support::editor::ui::painted_texts;
use test_support::wait::{LIVENESS, wait_until};

const FRAME: Duration = Duration::from_millis(17);
const ICON: &str = "/projects/project/icon";
const NOTICE: &str = "Some project icons didn't load.";

fn beside_a_project() -> Reader {
    let reader = Reader::open(messages(1), Motion::Reduced);
    reader.forge.publish(Event::Project {
        project: Project {
            id: ProjectId("project".into()),
            path: "/work/project".into(),
            name: "project".into(),
            seq: 200,
            created_at: 0,
            removed: false,
            web_url: None,
        },
    });
    reader.forge.publish(Event::Thread {
        thread: serde_json::from_value(serde_json::json!({
            "id": "thread",
            "project_id": "project",
            "title": "Open",
            "config": {"engine": "claude"},
            "activity_seq": 201,
            "activity_at": 1_699_999_999_000_i64,
            "read_seq": 201,
            "seq": 201,
            "created_at": 0,
            "updated_at": 0,
            "archived": false,
        }))
        .expect("a thread"),
    });
    reader
}

fn asked(reader: &mut Reader, path: &str) -> HeldRequest {
    let mut request = None;
    wait_until(path, LIVENESS, || {
        reader.runtime.dispatch_wake(&mut reader.app, window_id());
        reader.draw(FRAME);
        request = reader.forge.try_take("GET", path);
        request.is_some()
    });
    request.expect("invariant: waiting ends with the request")
}

fn fail(request: HeldRequest) {
    request.fail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "connection reset",
    );
}

#[test]
fn an_icon_that_fails_at_rest_offers_to_load_it_again() {
    let read_fails = |reader: &mut Reader| fail(asked(reader, ICON));
    let image_fails = |reader: &mut Reader| {
        asked(reader, ICON).respond(Some(BlobRef {
            hash: BlobHash("icon".into()),
            bytes: 64,
        }));
        fail(asked(reader, "/blobs/icon"));
    };
    let failures: [fn(&mut Reader); 2] = [read_fails, image_fails];
    for failure in failures {
        let mut reader = beside_a_project();
        failure(&mut reader);
        wait_until("the notice about project icons", LIVENESS, || {
            reader.runtime.dispatch_wake(&mut reader.app, window_id());
            reader.draw(FRAME);
            painted_texts(reader.app.ui.ui())
                .iter()
                .any(|text| text == NOTICE)
        });
    }
}
