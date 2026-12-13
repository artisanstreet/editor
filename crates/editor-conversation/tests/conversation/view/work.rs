use super::*;
use aqua_ui::element::Text;
use artisan_api::{ContentId, ContentRef, Output, ThreadId, ToolKind};
use editor_ui::theme::ThemeMode;
use std::cell::Cell;
use std::rc::Rc;

#[test]
fn stored_failures_keep_their_source_until_the_collapse_finishes() {
    let mut item = Item {
        id: ItemId("tool".into()),
        thread_id: ThreadId("thread".into()),
        position: 1,
        seq: 1,
        run_id: None,
        parent_id: None,
        status: Status::Failed,
        created_at: 0,
        updated_at: 0,
        kind: ItemKind::Tool {
            tool: ToolKind::Shell {
                command: "command".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: Some(Output {
                text: TextContent::Stored(ContentRef {
                    id: ContentId("a".repeat(64)),
                    bytes: 20000,
                    lines: 100,
                }),
                omitted_bytes: 0,
            }),
            exit_code: None,
            approval: None,
        },
    };
    for (status, state, expected) in [
        (Status::Failed, Details::Closed, false),
        (Status::Failed, Details::Open, true),
        (Status::Failed, Details::Closing, true),
        (Status::Done, Details::Open, false),
    ] {
        item.status = status;
        let opened = Cell::new(false);
        activity_row(
            &item,
            state,
            &HashMap::new(),
            ArtisanTheme::for_mode(ThemeMode::Dark),
            |text, _, _| Text::new(text).build(),
            Rc::new(|_| {}),
            || {
                opened.set(true);
                Ok::<_, std::convert::Infallible>(Text::new("loaded failure").build())
            },
            |details| details,
        )
        .expect("activity row");
        assert_eq!(opened.get(), expected);
    }
}

#[test]
fn the_chain_reports_declined_and_failed_actions_without_calling_them_successful() {
    use activity::ActivityCategory::Command;
    assert_eq!(
        chain_summary(&[Command], [Status::Declined].into_iter()),
        "Command declined"
    );
    assert_eq!(
        chain_summary(
            &[Command; 3],
            [Status::Failed, Status::Done, Status::Failed].into_iter()
        ),
        "Ran 3 commands · 2 failed"
    );
}
