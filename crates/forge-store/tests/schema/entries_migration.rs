use super::{MIGRATIONS, SchemaError, Upgrade, entries, migrate_to};
use crate::entries::VERSION;
use crate::entries::rebuild::{Standing, standing};
use crate::entries::tests::{
    Dice, assert_entries_match_items, other_kinds, project_everything, random_kind,
};
use crate::read::{self, RowsOf, tag, to_body};
use artisan_api::{
    BlobHash, EngineId, Item, ItemId, ItemKind, ItemsQuery, NoticeKind, PageRow, Phase, RowsView,
    Run, RunId, RunState, Seat, Status, ThreadId, ToolKind, Usage,
};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, params};

const BEFORE: usize = 44;
const ENTRIES: usize = 45;

fn upgrade() -> Upgrade {
    Upgrade::of(&crate::Environment::system())
}

fn insert(conn: &Connection, item: &Item) {
    conn.execute(
        include_str!("entries_migration/insert_item.sql"),
        params![
            item.id.as_str(),
            item.thread_id.as_str(),
            item.position,
            item.seq,
            item.run_id.as_ref().map(RunId::as_str),
            None::<&str>,
            tag(&item.status),
            to_body(item).unwrap(),
            crate::item_row::kind_type(&item.kind),
            item.parent_id.as_ref().map(ItemId::as_str),
            item.folds_into_work(),
        ],
    )
    .unwrap();
}

fn stored(kinds: impl IntoIterator<Item = ItemKind>) -> Connection {
    let mut conn = Connection::open_in_memory().unwrap();
    migrate_to(&mut conn, BEFORE, &upgrade()).unwrap();
    for (thread, seq) in [("t", 1), ("u", 2)] {
        conn.execute(
            include_str!("entries_migration/insert_thread.sql"),
            params![thread, seq],
        )
        .unwrap();
    }
    for (seq, (run, engine)) in [("run", EngineId::Antigravity), ("other", EngineId::Codex)]
        .into_iter()
        .enumerate()
    {
        let body = Run {
            config: None,
            id: run.into(),
            thread_id: "t".into(),
            engine,
            model: None,
            input_cutoff: 0,
            state: RunState::Running,
            usage: Usage::default(),
            session_id: None,
            seq: 0,
            started_at: 0,
            continuation: None,
            seat: Seat::Primary,
        };
        conn.execute(
            include_str!("entries_migration/insert_run.sql"),
            params![run, seq, to_body(&body).unwrap()],
        )
        .unwrap();
    }
    let kinds: Vec<ItemKind> = kinds.into_iter().collect();
    let top = 500.max(kinds.len() as u64);
    for (index, kind) in (0_u64..).zip(kinds) {
        let id = ItemId(format!("item-{index}"));
        insert(
            &conn,
            &Item {
                id,
                thread_id: ["t", "gone", "t", "u"][usize::try_from(index % 4).unwrap()].into(),
                position: top - index,
                seq: 1000 + index,
                run_id: [None, Some("run"), Some("other")][usize::try_from(index % 3).unwrap()]
                    .map(RunId::from),
                parent_id: (index % 5 == 0).then(|| ItemId("item-2".into())),
                status: [Status::Done, Status::Failed][usize::try_from(index % 2).unwrap()],
                created_at: 5,
                updated_at: 6,
                kind,
            },
        );
    }
    conn
}

fn every_kind() -> impl Iterator<Item = ItemKind> {
    let mut dice = Dice(0x00c0_ffee);
    other_kinds()
        .into_iter()
        .chain((0..200).map(move |_| random_kind(&mut dice, &[ItemId("item-2".into())])))
}

fn reply(text: &str) -> ItemKind {
    ItemKind::AssistantMessage {
        text: text.into(),
        phase: Phase::Final,
    }
}

fn rows(conn: &Connection, sql: &str) -> Vec<String> {
    conn.prepare(sql)
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn bodies(conn: &Connection) -> Vec<(String, Vec<u8>)> {
    conn.prepare(include_str!("entries_migration/bodies.sql"))
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn every_kind_of_item_keeps_its_body_and_gains_the_entry_a_save_would_write() {
    let mut conn = stored(every_kind());
    conn.execute(
        include_str!("entries_migration/insert_draft.sql"),
        [format!(r#"{{"images":["{}"]}}"#, "e".repeat(64))],
    )
    .unwrap();
    let before = bodies(&conn);

    migrate_to(&mut conn, ENTRIES, &upgrade()).unwrap();

    assert!(before.len() > 200);
    assert_eq!(bodies(&conn), before);
    let unprojected = pages(&conn);
    project_everything(&conn);
    assert_entries_match_items(&conn, "after migrating");
    assert_eq!(
        pages(&conn),
        unprojected,
        "pages read the same before and after the entries are projected"
    );
}

#[test]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "every other statement is authorised as usual"
)]
fn a_migration_stopped_at_any_step_leaves_the_old_schema_and_succeeds_the_next_time() {
    let mut conn = stored(every_kind());
    let old = (
        rows(&conn, include_str!("entries_migration/schema.sql")),
        bodies(&conn),
    );
    for stopped_at in [
        "thread_numbers",
        "entries",
        "blob_owners",
        "entries_projection",
        "runs_by_thread",
        "items_agent_message_target",
    ] {
        conn.authorizer(Some(move |context: AuthContext<'_>| {
            let touched = match context.action {
                AuthAction::CreateTable { table_name }
                | AuthAction::Insert { table_name }
                | AuthAction::DropTable { table_name } => table_name,
                AuthAction::CreateIndex { index_name, .. }
                | AuthAction::DropIndex { index_name, .. } => index_name,
                _ => return Authorization::Allow,
            };
            if touched == stopped_at {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .unwrap();
        let stopped = migrate_to(&mut conn, ENTRIES, &upgrade()).unwrap_err();
        conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)
            .unwrap();
        assert!(
            matches!(
                stopped,
                SchemaError::Step {
                    migration: ENTRIES,
                    ..
                }
            ),
            "{stopped_at}: {}",
            diagnostics::chain(&stopped)
        );
        let version: usize = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, BEFORE, "{stopped_at}");
        assert_eq!(
            (
                rows(&conn, include_str!("entries_migration/schema.sql")),
                bodies(&conn)
            ),
            old,
            "{stopped_at}"
        );
    }

    migrate_to(&mut conn, MIGRATIONS.len(), &upgrade()).unwrap();

    assert_eq!(bodies(&conn), old.1);
    project_everything(&conn);
    assert_entries_match_items(&conn, "after the retry");
}

const EVERYTHING: ItemsQuery = ItemsQuery {
    before: None,
    after: None,
    limit: None,
};

fn rows_of(conn: &Connection, thread: &ThreadId, of: RowsOf<'_>, view: RowsView) -> Vec<PageRow> {
    read::rows_page(conn, thread, of, &EVERYTHING, view)
        .unwrap()
        .rows
}

fn pages(conn: &Connection) -> Vec<Vec<PageRow>> {
    let agent = ItemId::from("item-2");
    ["t", "u", "gone"]
        .map(ThreadId::from)
        .iter()
        .flat_map(|thread| {
            [RowsOf::Transcript, RowsOf::Work, RowsOf::Agent(&agent)]
                .into_iter()
                .flat_map(|of| {
                    [RowsView::Chains, RowsView::Items].map(|view| rows_of(conn, thread, of, view))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn user_message(images: Vec<BlobHash>) -> ItemKind {
    ItemKind::UserMessage {
        text: "look".into(),
        images,
        steer: false,
        from_agent: None,
        sender: None,
    }
}

fn at(id: &str, position: u64, kind: ItemKind) -> Item {
    Item {
        id: id.into(),
        thread_id: "t".into(),
        position,
        seq: 2000 + position,
        run_id: Some("other".into()),
        parent_id: None,
        status: Status::Done,
        created_at: 5,
        updated_at: 6,
        kind,
    }
}

#[test]
fn bodies_that_do_not_read_keep_their_place_and_their_images_and_do_not_stop_the_upgrade() {
    let mut conn = stored(every_kind());
    let hash = |digit: &str| BlobHash(digit.repeat(64));
    insert(&conn, &at("picture", 900, user_message(vec![hash("1")])));
    insert(
        &conn,
        &at("pictures", 901, user_message(vec![hash("2"), hash("3")])),
    );
    conn.execute_batch(include_str!("entries_migration/change_bodies.sql"))
        .unwrap();
    let before = bodies(&conn);

    migrate_to(&mut conn, ENTRIES, &upgrade()).unwrap();
    let owners: Vec<(String, String)> = conn
        .prepare(include_str!("entries_migration/owners.sql"))
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        owners,
        [("picture", "1"), ("pictures", "2"), ("pictures", "3")]
            .map(|(item, digit)| (item.to_owned(), digit.repeat(64)))
    );
    project_everything(&conn);

    assert_eq!(standing(&conn).unwrap(), Standing::Current);
    assert_eq!(bodies(&conn), before);
    let unread = conn
        .prepare(include_str!("entries_migration/unread_entries.sql"))
        .unwrap()
        .query_map([VERSION], |_row| Ok(()))
        .unwrap()
        .count();
    assert_eq!(unread, 3, "the torn body, the binary one and the newer one");
}

const NOTIFIED: &str = "user\nThe following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the system as important information to pay attention to.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-23T08:44:29Z content=Task finished";

#[test]
fn a_notification_inside_an_antigravity_reply_is_not_drawn_but_stays_in_the_item() {
    let closed = format!("{NOTIFIED}\n</SYSTEM_MESSAGE>Clippy is clean.");
    let mut conn = stored([
        reply(&closed),
        reply(NOTIFIED),
        reply(&closed),
        reply("ends"),
        reply(&closed),
    ]);
    let before = bodies(&conn);

    migrate_to(&mut conn, ENTRIES, &upgrade()).unwrap();

    let drawn = |conn: &Connection| -> Vec<ItemKind> {
        ["gone", "t"]
            .map(ThreadId::from)
            .iter()
            .flat_map(|thread| rows_of(conn, thread, RowsOf::Transcript, RowsView::Items))
            .filter_map(|row| match row {
                PageRow::Item(item) => Some(item.kind),
                PageRow::Work(_) | PageRow::Chain(_) => None,
            })
            .collect()
    };
    let shown = [reply(""), reply("Clippy is clean."), reply(&closed)];
    assert_eq!(drawn(&conn), shown);
    project_everything(&conn);
    assert_eq!(drawn(&conn), shown);
    assert_eq!(bodies(&conn), before, "no stored text is lost");
    let kept = read::scoped_items_page(&conn, &"gone".into(), &EVERYTHING, None).unwrap();
    assert_eq!(kept.items[0].kind, reply(NOTIFIED));
}

fn search() -> ItemKind {
    ItemKind::Tool {
        tool: ToolKind::WebSearch {
            query: "sqlite".into(),
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    }
}

#[test]
fn items_that_share_a_position_or_have_none_get_the_next_free_one_and_all_stay_readable() {
    let mut conn = stored([]);
    for item in [
        at("work", 10, search()),
        at("reply", 10, reply("shares it across lanes")),
        at("later", 11, search()),
        at("same", 11, search()),
        at("far", 20, search()),
        at("below", 1, search()),
    ] {
        insert(&conn, &item);
    }
    conn.execute(
        include_str!("entries_migration/set_position.sql"),
        params!["below", -4],
    )
    .unwrap();

    migrate_to(&mut conn, ENTRIES, &upgrade()).unwrap();

    let positions: Vec<(String, u64)> = conn
        .prepare(include_str!("entries_migration/positions.sql"))
        .unwrap()
        .query_map(["t"], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let expected = [
        ("below", 1),
        ("work", 10),
        ("reply", 11),
        ("later", 12),
        ("same", 13),
        ("far", 20),
    ];
    assert_eq!(
        positions,
        expected.map(|(item, position)| (item.to_owned(), position))
    );
    let shown = |conn: &Connection| -> Vec<(ItemId, u64)> {
        let mut items = read::scoped_items_page(conn, &"t".into(), &EVERYTHING, None)
            .unwrap()
            .items;
        items.sort_by_key(|item| item.position);
        items
            .into_iter()
            .map(|item| (item.id, item.position))
            .collect()
    };
    let expected = expected.map(|(item, position)| (ItemId::from(item), position));
    assert_eq!(shown(&conn), expected);
    project_everything(&conn);
    assert_eq!(shown(&conn), expected);
    assert_entries_match_items(&conn, "after giving every item its own position");
    let spans: Vec<(u64, u64, u64)> = conn
        .prepare(include_str!("entries_migration/spans.sql"))
        .unwrap()
        .query_map(["t"], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(spans, [(1, 10, 2), (12, 20, 3)]);
    let shared = conn
        .execute(
            include_str!("entries_migration/set_position.sql"),
            params!["far", 10],
        )
        .unwrap_err();
    assert!(
        shared
            .to_string()
            .contains("another item of the thread has this position"),
        "{shared}"
    );
}

#[test]
fn the_space_an_upgrade_asks_for_covers_what_it_adds() {
    let notice = ItemKind::Notice {
        text: "ok".into(),
        kind: NoticeKind::Info,
    };
    let illustrated = |n: u64| {
        user_message(
            (0..3)
                .map(|image| BlobHash(format!("{:064x}", u128::from(n * 3 + image) << 90)))
                .collect(),
        )
    };
    for (name, kinds) in [
        (
            "replies",
            (0..4000).map(|_| reply("ok")).collect::<Vec<_>>(),
        ),
        ("notices", vec![notice; 4000]),
        ("images", (0..4000).map(illustrated).collect()),
    ] {
        let mut conn = stored(kinds);
        let size = |conn: &Connection| -> u64 {
            conn.query_row(
                include_str!("entries_migration/used_bytes.sql"),
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        let (before, needed) = (size(&conn), entries::needed(&conn).unwrap());
        migrate_to(&mut conn, ENTRIES, &upgrade()).unwrap();
        let added = size(&conn) - before;
        assert!(
            needed.database >= 2 * added && needed.sorting >= added,
            "{name}: the upgrade added {added} bytes and asked for {needed:?}"
        );
    }
}
