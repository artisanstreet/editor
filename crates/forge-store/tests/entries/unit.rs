use super::rebuild::{Stage, Standing, standing, step};
use super::{Lane, NumberedThread, POSITION_MASK, Projection, VERSION, drawn};
use crate::item_row::StoredRow;
use crate::read::{from_body, tag};
use crate::{NewItem, Store};
use artisan_api::activity::{ActivityCategory, chain_member};
use artisan_api::{
    BlobHash, Collection, CreateProject, CreateThread, EngineConfig, EngineId, FileChange, FileOp,
    Item, ItemId, ItemKind, ItemsQuery, NoticeKind, Output, PageRow, Phase, ProjectId, RowsView,
    Run, RunId, RunOutcome, RunState, Status, ThreadId, ToolKind, WorkChain, WorkSpan,
};
use rusqlite::Connection;
use std::collections::BTreeMap;

pub(crate) struct Dice(pub(crate) u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % sides as u64).expect("a roll is below the side count")
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[self.roll(from.len())].clone()
    }
}

fn tool(tool: ToolKind, output: Option<&str>) -> ItemKind {
    ItemKind::Tool {
        tool,
        title: None,
        output: output.map(Output::from_text),
        exit_code: Some(0),
        approval: None,
    }
}

pub(crate) fn other_kinds() -> Vec<ItemKind> {
    serde_json::from_str(include_str!("kinds.json")).unwrap()
}

fn random_tool(dice: &mut Dice, words: &str, agent: Option<ItemId>) -> ItemKind {
    match dice.roll(6) {
        0 => tool(
            ToolKind::Shell {
                command: format!("cargo test {words}\nmore").as_str().into(),
                cwd: None,
                background: false,
                watch: false,
            },
            Some("a long output\nof two lines"),
        ),
        1 => tool(
            ToolKind::Read {
                path: dice.pick(&["src/main.rs", "shot.png"]).into(),
                range: None,
            },
            None,
        ),
        2 => tool(
            ToolKind::Edit {
                changes: Collection::Inline(vec![FileChange {
                    path: "a.rs".into(),
                    op: dice.pick(&[FileOp::Add, FileOp::Modify]),
                    diff: Some("@@ -1 +1 @@\n-old\n+new\n".into()),
                }]),
            },
            None,
        ),
        3 => tool(
            ToolKind::Mcp {
                server: "artisan".into(),
                tool: "recall".into(),
                input: Some(dice.pick(&["{}", r#"{"names":["one","two"]}"#]).into()),
            },
            Some("memories"),
        ),
        4 => tool(
            ToolKind::AgentMessage {
                recipient: "agent".into(),
                target: agent,
                summary: None,
                text: words.into(),
                direction: artisan_api::MessageDirection::Sent,
            },
            None,
        ),
        _ => tool(
            ToolKind::Shell {
                command: "cat long.txt".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            Some(&"a line of a long file\n".repeat(3000)),
        ),
    }
}

pub(crate) fn random_kind(dice: &mut Dice, known: &[ItemId]) -> ItemKind {
    let words = dice.pick(&["short", "two\nlines", "# Title\n\n- one\n- two\n\ntext"]);
    let agent = (!known.is_empty()).then(|| dice.pick(known));
    match dice.roll(13) {
        0..=4 => random_tool(dice, words, agent),
        5..=6 => dice.pick(&other_kinds()),
        7 => ItemKind::Agent {
            name: None,
            description: "review".into(),
            prompt: Some(words.into()),
            agent_id: None,
            context_used: None,
            model: None,
            background: false,
            result: None,
            label: Some("reviewer".into()),
            engine: Some(EngineId::Codex),
            thread: None,
            machine: None,
        },
        8 => ItemKind::UserMessage {
            text: words.into(),
            images: [
                Vec::new(),
                vec![BlobHash("a".repeat(64))],
                vec![BlobHash("b".repeat(64)), BlobHash("a".repeat(64))],
            ][dice.roll(3)]
            .clone(),
            steer: dice.roll(2) == 0,
            from_agent: agent.filter(|_| dice.roll(2) == 0),
            sender: None,
        },
        9 => ItemKind::Plan {
            steps: Collection::default(),
            proposal: (dice.roll(2) == 0).then(|| words.into()),
            approval: None,
        },
        10 => ItemKind::Notice {
            kind: dice.pick(&[
                NoticeKind::Info,
                NoticeKind::Goal {
                    state: "active".into(),
                },
            ]),
            text: words.into(),
        },
        11 => ItemKind::Image {
            blob: BlobHash(dice.pick(&["c", "d"]).repeat(64)),
            caption: None,
            source: artisan_api::ImageSource::Reply,
        },
        _ => ItemKind::AssistantMessage {
            text: words.into(),
            phase: dice.pick(&[Phase::Commentary, Phase::Final]),
        },
    }
}

struct Expected {
    key: i64,
    item: Item,
    projection: Projection,
}

pub(crate) fn assert_entries_match_items(conn: &Connection, when: &str) {
    let mut expected: Vec<Expected> = conn
        .prepare(include_str!("numbered_bodies.sql"))
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .map(|row| {
            let (number, body) = row.unwrap();
            let item: Item = from_body(&body).unwrap();
            let (row, stored_number) = StoredRow::read(conn, &item.id).unwrap();
            assert_eq!(stored_number, Some(number), "{when}: {}", item.id);
            let place = row.placement.place();
            let projection = Projection::of(&item, &drawn(conn, &item).unwrap().kind).unwrap();
            Expected {
                key: NumberedThread::new(&item.thread_id, number)
                    .key(Lane::of(&place), item.position)
                    .value(),
                item,
                projection,
            }
        })
        .collect();
    expected.sort_by_key(|row| row.key);
    let mut statement = conn.prepare(include_str!("every_entry.sql")).unwrap();
    let mut rows = statement.query([]).unwrap();
    for Expected {
        key,
        item,
        projection,
    } in expected
    {
        let row = rows
            .next()
            .unwrap()
            .unwrap_or_else(|| panic!("{when}: {} has an entry", item.id));
        let text = |at: usize| row.get::<_, Option<String>>(at).unwrap();
        let number = |at: usize| row.get::<_, Option<i64>>(at).unwrap();
        let count = |value: u64| Some(i64::try_from(value).unwrap());
        let target = if let ItemKind::Tool {
            tool: ToolKind::AgentMessage { target, .. },
            ..
        } = &item.kind
        {
            target.as_ref().map(ToString::to_string)
        } else {
            None
        };
        assert_eq!(number(0), Some(key), "{when}: {}", item.id);
        assert_eq!(text(1).as_deref(), Some(item.id.as_str()), "{when}");
        assert_eq!(text(2), item.run_id.as_ref().map(ToString::to_string));
        assert_eq!(text(3), item.parent_id.as_ref().map(ToString::to_string));
        assert_eq!(number(4), count(item.position));
        assert_eq!(text(5), target);
        assert_eq!(number(6), count(item.seq), "{when}: {}", item.id);
        assert_eq!(text(7), Some(tag(&item.status)));
        assert_eq!(number(8), Some(item.created_at));
        assert_eq!(number(9), Some(item.updated_at));
        assert_eq!(
            text(10).as_deref(),
            Some(crate::item_row::kind_type(&item.kind))
        );
        assert_eq!(number(11), Some(VERSION), "{when}: {}", item.id);
        assert_eq!(text(12), projection.activity);
        assert_eq!(number(13), count(projection.bytes));
        assert_eq!(number(14), count(projection.lines));
        assert_eq!(number(15), projection.leaves.and_then(count));
        assert_eq!(number(16), Some(i64::from(projection.whole)));
        assert_eq!(text(17).as_ref(), Some(&projection.entry));
    }
    assert!(
        rows.next().unwrap().is_none(),
        "{when}: no entry is left over"
    );
    assert_eq!(
        hashes(conn, include_str!("blob_owner_hashes.sql")),
        hashes(conn, include_str!("referenced_hashes.sql")),
        "{when}: every referenced image has its owner and no other"
    );
}

pub(crate) fn project_everything(conn: &Connection) {
    let mut stage = Stage::Begin;
    while stage != Stage::Finished {
        stage = step(conn, stage, || false).unwrap();
    }
}

fn hashes(conn: &Connection, sql: &str) -> Vec<(String, String, String)> {
    conn.prepare(sql)
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

struct World {
    dir: tempfile::TempDir,
    store: Store,
    threads: [ThreadId; 2],
    items: BTreeMap<ItemId, Item>,
    dice: Dice,
}

const EXPANDED: [&str; 2] = ["live", "failed"];

fn run(thread: &ThreadId, id: &str, state: RunState) -> Run {
    Run {
        config: None,
        id: id.into(),
        thread_id: thread.clone(),
        engine: EngineId::Codex,
        model: None,
        input_cutoff: 0,
        state,
        usage: artisan_api::Usage::default(),
        session_id: None,
        seq: 0,
        started_at: 0,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

const fn ended(outcome: RunOutcome) -> RunState {
    RunState::Finished {
        outcome,
        error: None,
        ended_at: 1,
    }
}

impl World {
    async fn new(seed: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let project = store
            .create_project(CreateProject {
                id: ProjectId::new(),
                path: "/work".into(),
                name: None,
            })
            .await
            .unwrap();
        let threads = ["first", "second"].map(ThreadId::from);
        for thread in &threads {
            store
                .create_thread(CreateThread {
                    id: thread.clone(),
                    project_id: project.id.clone(),
                    config: EngineConfig::new(EngineId::Codex),
                    title: None,
                    parent_thread_id: None,
                    spawned_by: None,
                })
                .await
                .unwrap();
        }
        for (id, state) in [
            ("done", ended(RunOutcome::Done)),
            ("live", RunState::Running),
            ("failed", ended(RunOutcome::Failed)),
        ] {
            store.upsert_run(run(&threads[0], id, state)).await.unwrap();
        }
        Self {
            dir,
            store,
            threads,
            items: BTreeMap::new(),
            dice: Dice(seed),
        }
    }

    fn connection(&self) -> Connection {
        Connection::open(self.dir.path().join("forge.sqlite3")).unwrap()
    }

    async fn change(&mut self) {
        let known: Vec<ItemId> = self.items.keys().cloned().collect();
        let dice = &mut self.dice;
        let old = (!known.is_empty() && dice.roll(3) == 0)
            .then(|| self.items[&dice.pick(&known)].clone());
        let kind = match &old {
            Some(old) if dice.roll(2) == 0 => old.kind.clone(),
            Some(_) | None => random_kind(dice, &known),
        };
        let id = old.as_ref().map_or_else(ItemId::new, |old| old.id.clone());
        let parent_id = (!known.is_empty() && dice.roll(4) == 0)
            .then(|| dice.pick(&known))
            .filter(|parent| *parent != id);
        let native_id = (dice.roll(3) == 0).then(|| format!("native-{id}"));
        let thread_id = old.map_or_else(
            || self.threads[usize::from(dice.roll(8) == 0)].clone(),
            |old| old.thread_id,
        );
        let new = NewItem {
            id,
            thread_id,
            run_id: dice.pick(&[
                None,
                Some("done".into()),
                Some("live".into()),
                Some("live".into()),
                Some("failed".into()),
            ]),
            parent_id,
            native_id,
            status: dice.pick(&[Status::Done, Status::Running, Status::AwaitingUser]),
            kind,
        };
        let item = self.store.upsert_item(new).await.unwrap();
        self.items.insert(item.id.clone(), item);
    }

    fn within(&self, (after, before): (u64, u64)) -> Vec<&Item> {
        let mut items: Vec<&Item> = self
            .items
            .values()
            .filter(|item| {
                item.thread_id == self.threads[0] && item.position > after && item.position < before
            })
            .collect();
        items.sort_by_key(|item| item.position);
        items
    }
}

fn fold(items: &[&Item], view: RowsView) -> Vec<PageRow> {
    let mut rows: Vec<PageRow> = Vec::new();
    for item in items {
        let category = match view {
            RowsView::Chains => chain_member(item),
            RowsView::Items => None,
        };
        match (category, rows.last_mut()) {
            (Some(category), Some(PageRow::Chain(chain))) if chain.run_id == item.run_id => {
                chain.include(item.position, item.id.clone(), category);
            }
            (Some(category), _) => rows.push(PageRow::Chain(WorkChain::of(
                item.run_id.clone(),
                item.position,
                item.id.clone(),
                category,
            ))),
            (None, _) => rows.push(PageRow::Item(Box::new(item.for_transcript()))),
        }
    }
    rows
}

fn worked(item: &Item) -> bool {
    matches!(
        item.kind,
        ItemKind::Tool { .. } | ItemKind::Agent { .. } | ItemKind::Plan { .. }
    )
}

fn spans<'i>(items: &[&'i Item]) -> Vec<Vec<&'i Item>> {
    let mut groups: Vec<Vec<&Item>> = Vec::new();
    for item in items.iter().filter(|item| item.parent_id.is_none()) {
        match groups.last_mut() {
            Some(group)
                if item.folds_into_work()
                    && group[0].folds_into_work()
                    && group[0].run_id == item.run_id =>
            {
                group.push(item);
            }
            _ => groups.push(vec![item]),
        }
    }
    groups
}

fn transcript(items: &[&Item], view: RowsView) -> Vec<PageRow> {
    spans(items)
        .into_iter()
        .flat_map(|group| {
            let run = group[0].run_id.as_ref().map(RunId::as_str);
            if !group[0].folds_into_work() {
                return fold(&group, RowsView::Items);
            }
            if run.is_some_and(|run| EXPANDED.contains(&run)) {
                return fold(&group, view);
            }
            vec![PageRow::Work(WorkSpan {
                run_id: group[0].run_id.clone(),
                first: group[0].position,
                last: group[group.len() - 1].position,
                count: u32::try_from(group.len()).unwrap(),
                worked: group.iter().any(|item| worked(item)),
            })]
        })
        .collect()
}

fn work(items: &[&Item], view: RowsView) -> Vec<PageRow> {
    spans(items)
        .into_iter()
        .filter(|group| group[0].folds_into_work())
        .flat_map(|group| fold(&group, view))
        .collect()
}

fn agent(items: &[&Item], agent: &ItemId, view: RowsView) -> Vec<PageRow> {
    let own: Vec<&Item> = items
        .iter()
        .copied()
        .filter(|item| match (&item.parent_id, &item.kind) {
            (Some(parent), _) => parent == agent,
            (
                None,
                ItemKind::Tool {
                    tool: ToolKind::AgentMessage { target, .. },
                    ..
                },
            ) => target.as_ref() == Some(agent),
            (None, _) => false,
        })
        .collect();
    fold(&own, view)
}

#[tokio::test(flavor = "multi_thread")]
async fn rows_and_entries_follow_the_items_through_every_kind_of_change() {
    for seed in [0x9e37_79b9_7f4a_7c15, 0x2545_f491_4f6c_dd1d, 7, 99] {
        let mut world = World::new(seed).await;
        let conn = world.connection();
        for step in 0..260 {
            world.change().await;
            if step % 20 == 0 {
                assert_entries_match_items(&conn, &format!("seed {seed:#x}, step {step}"));
            }
            let last = world.store.head() + 2;
            let mut end = || world.dice.roll(usize::try_from(last).unwrap()) as u64;
            let (one, other) = (end(), end());
            let (low, high) = (one.min(other), one.max(other));
            let limit = world.dice.pick(&[None, Some(1), Some(3), Some(8)]);
            let view = world.dice.pick(&[RowsView::Chains, RowsView::Items]);
            let (query, bounds) = match world.dice.roll(4) {
                0 => ((None, None), (0, u64::MAX)),
                1 => ((None, Some(high)), (0, high)),
                2 => ((Some(low), None), (low, u64::MAX)),
                _ => ((Some(low), Some(high)), (low, high)),
            };
            let query = ItemsQuery {
                after: query.0,
                before: query.1,
                limit,
            };
            let forward = query.after.is_some();
            let items = world.within(bounds);
            let shown = |mut rows: Vec<PageRow>| {
                let limit = limit.map_or(usize::MAX, |limit| limit as usize);
                let more = rows.len() > limit;
                if more && forward {
                    rows.truncate(limit);
                } else if more {
                    rows.drain(..rows.len() - limit);
                }
                (rows, more)
            };
            let (thread, store) = (&world.threads[0], &world.store);
            let context = format!("seed {seed:#x}, step {step}, {query:?}, {view:?}");
            let page = store
                .transcript_row_page(thread, query.clone(), view)
                .await
                .unwrap();
            assert_eq!(
                (page.rows, page.more),
                shown(transcript(&items, view)),
                "transcript: {context}"
            );
            let page = store
                .work_row_page(thread, query.clone(), view)
                .await
                .unwrap();
            assert_eq!(
                (page.rows, page.more),
                shown(work(&items, view)),
                "work: {context}"
            );
            for owner in items.iter().take(3).map(|item| &item.id) {
                let page = store
                    .agent_row_page(thread, owner, query.clone(), view)
                    .await
                    .unwrap();
                assert_eq!(
                    (page.rows, page.more),
                    shown(agent(&items, owner, view)),
                    "agent {owner}: {context}"
                );
            }
        }
        assert_entries_match_items(&conn, &format!("seed {seed:#x}, at the end"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn full_pages_of_an_agent_and_of_the_top_level_carry_whole_items() {
    let mut world = World::new(0x51_7cc1).await;
    for _ in 0..200 {
        world.change().await;
    }
    let items = world.within((0, u64::MAX));
    let everything = |limit| ItemsQuery {
        before: None,
        after: None,
        limit: Some(limit),
    };
    let top: Vec<Item> = items
        .iter()
        .filter(|item| item.parent_id.is_none())
        .map(|item| (*item).clone())
        .collect();
    let page = world
        .store
        .transcript_page(&world.threads[0], None, everything(500))
        .await
        .unwrap();
    assert_eq!(page.items, top);
    assert!(!page.more);
    let page = world
        .store
        .transcript_page(&world.threads[0], None, everything(7))
        .await
        .unwrap();
    assert_eq!(page.items, top[top.len() - 7..]);
    assert!(page.more);
    let mut messaged = 0;
    for owner in items.iter().map(|item| &item.id) {
        let positions: Vec<u64> = agent(&items, owner, RowsView::Items)
            .iter()
            .map(PageRow::first)
            .collect();
        let expected: Vec<Item> = items
            .iter()
            .filter(|item| positions.contains(&item.position))
            .map(|item| (*item).clone())
            .collect();
        messaged += expected
            .iter()
            .filter(|item| item.parent_id.is_none())
            .count();
        let page = world
            .store
            .transcript_page(&world.threads[0], Some(owner), everything(500))
            .await
            .unwrap();
        assert_eq!(page.items, expected, "agent {owner}");
    }
    assert!(
        messaged > 0,
        "messages sent to an agent are part of its page"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn delivering_messages_keeps_their_text_and_rebuilds_an_outdated_entry() {
    let world = World::new(1).await;
    let thread = &world.threads[0];
    let mut queued = Vec::new();
    for (id, text) in [("a", "First\nsecond line"), ("b", "Follow up")] {
        queued.push(
            world
                .store
                .upsert_item(saved(thread, id, Status::Running, message(text)))
                .await
                .unwrap(),
        );
    }
    let conn = world.connection();
    let number = super::numbered(&conn, thread).unwrap().unwrap();
    let outdated = number.key(Lane::Visible, queued[1].position);
    conn.execute(include_str!("write_elsewhere.sql"), [outdated.value()])
        .unwrap();

    let run = RunId::from("live");
    world
        .store
        .accept_inputs(
            thread.clone(),
            run.clone(),
            queued.iter().map(|item| item.id.clone()).collect(),
            crate::Delivered::Initial,
        )
        .await
        .unwrap();

    let page = world
        .store
        .transcript_page(
            thread,
            None,
            ItemsQuery {
                before: None,
                after: None,
                limit: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), queued.len());
    for (before, after) in queued.iter().zip(&page.items) {
        assert_eq!(before.kind, after.kind);
        assert_eq!(after.run_id.as_ref(), Some(&run));
        assert_eq!(after.status, Status::Done);
    }
    assert_entries_match_items(&conn, "after delivery");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_status_alone_reads_back_like_the_item_it_belongs_to() {
    let world = World::new(1).await;
    let thread = &world.threads[0];
    let mut new = NewItem {
        id: "build".into(),
        thread_id: thread.clone(),
        run_id: Some("live".into()),
        parent_id: None,
        native_id: None,
        status: Status::Running,
        kind: tool(
            ToolKind::Shell {
                command: "make\nmake test".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            Some("ok"),
        ),
    };
    let started = world.store.upsert_item(new.clone()).await.unwrap();
    new.status = Status::Failed;
    let failed = world.store.upsert_item(new).await.unwrap();
    assert!(failed.seq > started.seq);
    let page = world
        .store
        .work_row_page(
            thread,
            ItemsQuery {
                before: None,
                after: None,
                limit: None,
            },
            RowsView::Items,
        )
        .await
        .unwrap();
    assert_eq!(
        page.rows,
        [PageRow::Item(Box::new(failed.for_transcript()))]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_approval_that_is_over_is_drawn_without_its_details_though_only_the_status_changed()
 {
    let world = World::new(1).await;
    let thread = &world.threads[0];
    let owner = ItemId::from("agent");
    let kind = other_kinds()
        .into_iter()
        .find(|kind| matches!(kind, ItemKind::Tool { approval: Some(approval), .. } if approval.decision.is_none()))
        .unwrap();
    let mut new = NewItem {
        id: "approval".into(),
        thread_id: thread.clone(),
        run_id: Some("live".into()),
        parent_id: Some(owner.clone()),
        native_id: None,
        status: Status::AwaitingUser,
        kind,
    };
    let page = || {
        world.store.agent_row_page(
            thread,
            &owner,
            ItemsQuery {
                before: None,
                after: None,
                limit: None,
            },
            RowsView::Items,
        )
    };
    let asked = world.store.upsert_item(new.clone()).await.unwrap();
    assert_eq!(asked.for_transcript().kind, asked.kind);
    assert_eq!(
        page().await.unwrap().rows,
        [PageRow::Item(Box::new(asked.clone()))]
    );
    new.status = Status::Cancelled;
    let settled = world.store.upsert_item(new).await.unwrap();
    assert_ne!(settled.for_transcript().kind, asked.kind);
    assert_eq!(
        page().await.unwrap().rows,
        [PageRow::Item(Box::new(settled.for_transcript()))]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn paging_an_agent_row_by_row_meets_its_items_and_its_messages_once_each() {
    let world = World::new(1).await;
    let thread = &world.threads[0];
    let owner = ItemId::from("agent");
    let mut own = Vec::new();
    for index in 0..12 {
        let messaged = index % 3 == 0;
        let kind = if messaged {
            tool(
                ToolKind::AgentMessage {
                    recipient: "agent".into(),
                    target: Some(owner.clone()),
                    summary: None,
                    text: "Hurry up".into(),
                    direction: artisan_api::MessageDirection::Sent,
                },
                None,
            )
        } else {
            tool(
                ToolKind::WebSearch {
                    query: "sqlite".into(),
                },
                None,
            )
        };
        let item = world
            .store
            .upsert_item(NewItem {
                id: ItemId::new(),
                thread_id: thread.clone(),
                run_id: Some("live".into()),
                parent_id: (!messaged).then(|| owner.clone()),
                native_id: None,
                status: Status::Done,
                kind,
            })
            .await
            .unwrap();
        own.push(item.position);
    }
    for backward in [true, false] {
        let mut met = Vec::new();
        let mut from = None;
        loop {
            let (before, after) = if backward {
                (from, None)
            } else {
                (None, Some(from.unwrap_or(0)))
            };
            let query = ItemsQuery {
                before,
                after,
                limit: Some(1),
            };
            let page = world
                .store
                .agent_row_page(thread, &owner, query, RowsView::Items)
                .await
                .unwrap();
            let [row] = page.rows.as_slice() else {
                panic!("one row per page: {:?}", page.rows)
            };
            met.push(row.first());
            from = met.last().copied();
            if !page.more {
                break;
            }
            assert!(met.len() < own.len(), "every page moves on");
        }
        if backward {
            met.reverse();
        }
        assert_eq!(met, own, "backward: {backward}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn entries_of_another_version_read_like_current_ones_and_are_projected_again_at_the_next_start()
 {
    let mut world = World::new(0xdead_beef).await;
    for _ in 0..200 {
        world.change().await;
    }
    let everything = ItemsQuery {
        before: None,
        after: None,
        limit: None,
    };
    let conn = world.connection();
    conn.execute_batch(include_str!("project_elsewhere.sql"))
        .unwrap();
    assert_eq!(standing(&conn).unwrap(), Standing::Outdated);
    let items = world.within((0, u64::MAX));
    let thread = &world.threads[0];
    for view in [RowsView::Chains, RowsView::Items] {
        let page = world
            .store
            .transcript_row_page(thread, everything.clone(), view)
            .await
            .unwrap();
        assert_eq!(page.rows, transcript(&items, view), "{view:?}");
        for owner in items.iter().map(|item| &item.id) {
            let page = world
                .store
                .agent_row_page(thread, owner, everything.clone(), view)
                .await
                .unwrap();
            assert_eq!(page.rows, agent(&items, owner, view), "{view:?} of {owner}");
        }
    }
    let World { dir, store, .. } = world;
    drop(store);
    let _store = Store::open(dir.path()).unwrap();
    test_support::wait::wait_until(
        "every entry is projected again",
        test_support::wait::LIVENESS,
        || standing(&conn).unwrap() == Standing::Current,
    );
    assert_entries_match_items(&conn, "after the rebuild");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_of_another_version_written_behind_the_rebuild_is_projected_before_it_ends() {
    let mut world = World::new(0xfeed).await;
    for _ in 0..200 {
        world.change().await;
    }
    let conn = world.connection();
    conn.execute_batch(include_str!("project_elsewhere.sql"))
        .unwrap();
    let mut stage = step(&conn, Stage::Begin, || false).unwrap();
    stage = step(&conn, stage, || true).unwrap();
    let Stage::After(behind) = stage else {
        panic!("one entry is projected: {stage:?}")
    };
    conn.execute(include_str!("write_elsewhere.sql"), [behind])
        .unwrap();
    while stage != Stage::Finished {
        assert_eq!(standing(&conn).unwrap(), Standing::Outdated);
        stage = step(&conn, stage, || false).unwrap();
    }
    assert_entries_match_items(&conn, "after the rebuild met the late write");
    conn.execute(include_str!("write_elsewhere.sql"), [behind])
        .unwrap();
    assert_eq!(
        standing(&conn).unwrap(),
        Standing::Outdated,
        "a write after the rebuild asks for another one"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_whose_body_names_another_position_opens_saves_and_stays_in_its_place() {
    for status in [Status::Running, Status::Done] {
        let world = World::new(1).await;
        let thread = world.threads[0].clone();
        let new = |id: &str, status, query: &str| NewItem {
            id: id.into(),
            thread_id: thread.clone(),
            run_id: Some("live".into()),
            parent_id: None,
            native_id: None,
            status,
            kind: tool(
                ToolKind::WebSearch {
                    query: query.into(),
                },
                None,
            ),
        };
        for id in ["a", "b", "c"] {
            world
                .store
                .upsert_item(new(id, status, "before"))
                .await
                .unwrap();
        }
        let conn = world.connection();
        let World { dir, store, .. } = world;
        drop(store);
        conn.execute_batch(include_str!("../memories/downgrade_to_v43.sql"))
            .unwrap();
        conn.execute_batch(include_str!("disagree.sql")).unwrap();
        let store = Store::open(dir.path()).unwrap();
        for id in ["b", "c"] {
            store
                .upsert_item(new(id, Status::Done, "after"))
                .await
                .unwrap();
        }
        let page = store
            .work_row_page(
                &thread,
                ItemsQuery {
                    before: None,
                    after: None,
                    limit: None,
                },
                RowsView::Items,
            )
            .await
            .unwrap();
        let shown: Vec<(&str, u64)> = page
            .rows
            .iter()
            .map(|row| match row {
                PageRow::Item(item) => (item.id.as_str(), item.position),
                PageRow::Work(_) | PageRow::Chain(_) => panic!("only items: {row:?}"),
            })
            .collect();
        assert_eq!(
            shown.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert!(shown.is_sorted_by(|(_, left), (_, right)| left < right));
        test_support::wait::wait_until(
            "every entry is projected",
            test_support::wait::LIVENESS,
            || standing(&conn).unwrap() == Standing::Current,
        );
        assert_entries_match_items(&conn, &format!("{status:?} items"));
    }
}

fn message(text: &str) -> ItemKind {
    ItemKind::UserMessage {
        text: text.into(),
        images: Vec::new(),
        steer: false,
        from_agent: None,
        sender: None,
    }
}

fn saved(thread: &ThreadId, id: &str, status: Status, kind: ItemKind) -> NewItem {
    NewItem {
        id: id.into(),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status,
        kind,
    }
}

fn reopened_after_sharing(world: World, moved: &[&str], onto: &str) -> (tempfile::TempDir, Store) {
    let conn = world.connection();
    let World { dir, store, .. } = world;
    drop(store);
    conn.execute_batch(include_str!("../memories/downgrade_to_v43.sql"))
        .unwrap();
    for item in moved {
        conn.execute(include_str!("share_position.sql"), [item, onto])
            .unwrap();
    }
    let store = Store::open(dir.path()).unwrap();
    (dir, store)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_whose_newest_positions_were_repaired_is_sent_again_and_takes_messages() {
    for (moved, onto, shifted) in [
        (&["d"][..], "e", 1),
        (&["c", "d"], "e", 2),
        (&["a"], "b", 1),
    ] {
        let world = World::new(1).await;
        world
            .store
            .upsert_run(run(&world.threads[0], "live", ended(RunOutcome::Done)))
            .await
            .unwrap();
        let thread = world.threads[1].clone();
        for id in ["a", "b", "c", "d", "e"] {
            world
                .store
                .upsert_item(saved(&thread, id, Status::Running, message(id)))
                .await
                .unwrap();
        }
        let head = world.store.head();
        assert_eq!(
            world
                .store
                .item(&"e".into())
                .await
                .unwrap()
                .unwrap()
                .position,
            head,
            "the last item has the newest position of the store"
        );
        let (_dir, store) = reopened_after_sharing(world, moved, onto);

        assert!(!store.transcript_unchanged(&thread, head).await.unwrap());
        let last = store.item(&"e".into()).await.unwrap().unwrap();
        assert_eq!(last.position, head + shifted, "{moved:?} share with {onto}");
        store
            .cancel_pending_inputs(thread.clone(), store.head())
            .await
            .unwrap();
        for id in ["a", "b", "c", "d", "e"] {
            let item = store.item(&id.into()).await.unwrap().unwrap();
            assert_eq!(item.status, Status::Cancelled, "message {id}");
        }
        for id in ["f", "g"] {
            store
                .upsert_item(saved(&thread, id, Status::Done, message(id)))
                .await
                .unwrap();
        }
        let everything = ItemsQuery {
            before: None,
            after: None,
            limit: None,
        };
        let page = store
            .transcript_page(&thread, None, everything)
            .await
            .unwrap();
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "c", "d", "e", "f", "g"]
        );
        assert!(
            page.items
                .is_sorted_by(|one, next| one.position < next.position)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_held_back_by_a_failed_run_stays_held_back_when_its_position_is_repaired() {
    let world = World::new(1).await;
    let thread = world.threads[1].clone();
    let mut newest = 0;
    for id in ["earlier", "held"] {
        newest = world
            .store
            .upsert_item(saved(&thread, id, Status::Running, message(id)))
            .await
            .unwrap()
            .seq;
    }
    world
        .store
        .upsert_run(Run {
            input_cutoff: newest,
            ..run(&thread, "refused", ended(RunOutcome::Failed))
        })
        .await
        .unwrap();
    assert!(!world.store.has_runnable_input(&thread).await.unwrap());
    let head = world.store.head();
    let (_dir, store) = reopened_after_sharing(world, &["earlier"], "held");

    assert_eq!(
        store.item(&"held".into()).await.unwrap().unwrap().position,
        newest + 1
    );
    assert!(!store.has_runnable_input(&thread).await.unwrap());
    assert!(!store.transcript_unchanged(&thread, head).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_is_known_by_its_row_when_its_body_names_another_item() {
    let world = World::new(1).await;
    let thread = world.threads[0].clone();
    for id in ["b", "c"] {
        world
            .store
            .upsert_item(saved(&thread, id, Status::Running, message(id)))
            .await
            .unwrap();
    }
    let kept = world.store.item(&"b".into()).await.unwrap().unwrap();
    let other = world.store.item(&"c".into()).await.unwrap().unwrap();
    let conn = world.connection();
    conn.execute_batch(include_str!("name_another.sql"))
        .unwrap();

    assert_eq!(
        world.store.item(&"b".into()).await.unwrap().unwrap(),
        kept,
        "its row says which item it is"
    );
    let everything = ItemsQuery {
        before: None,
        after: None,
        limit: None,
    };
    let page = world
        .store
        .transcript_page(&thread, None, everything)
        .await
        .unwrap();
    assert_eq!(page.items, [kept.clone(), other.clone()]);
    let changed = world
        .store
        .upsert_item(saved(&thread, "b", Status::Done, message("after")))
        .await
        .unwrap();
    assert_eq!(
        (&changed.id, &changed.thread_id, changed.position),
        (&kept.id, &kept.thread_id, kept.position)
    );
    assert_eq!(
        world.store.item(&"c".into()).await.unwrap().unwrap(),
        other,
        "the item named in the body is untouched"
    );
    assert_entries_match_items(&conn, "after saving the item again");
}

#[tokio::test(flavor = "multi_thread")]
async fn entries_without_an_item_are_removed_and_the_store_keeps_saving() {
    let world = World::new(1).await;
    let thread = world.threads[0].clone();
    for id in ["a", "b", "c"] {
        world
            .store
            .upsert_item(saved(&thread, id, Status::Done, message(id)))
            .await
            .unwrap();
    }
    let conn = world.connection();
    let World { dir, store, .. } = world;
    drop(store);
    conn.execute_batch(include_str!("orphans.sql")).unwrap();

    let store = Store::open(dir.path()).unwrap();
    test_support::wait::wait_until(
        "every entry is projected",
        test_support::wait::LIVENESS,
        || standing(&conn).unwrap() == Standing::Current,
    );
    store
        .upsert_item(saved(&thread, "d", Status::Done, message("d")))
        .await
        .unwrap();
    assert_entries_match_items(&conn, "after removing the entries without an item");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_zero_rows_still_moves_on() {
    let mut world = World::new(3).await;
    for _ in 0..40 {
        world.change().await;
    }
    let (mut after, mut met) = (0, 0);
    loop {
        let query = ItemsQuery {
            before: None,
            after: Some(after),
            limit: Some(0),
        };
        let page = world
            .store
            .transcript_row_page(&world.threads[0], query, RowsView::Items)
            .await
            .unwrap();
        assert_eq!(page.rows.len(), 1);
        met += 1;
        after = page.rows[0].last();
        if !page.more {
            break;
        }
    }
    let items = world.within((0, u64::MAX));
    assert_eq!(met, transcript(&items, RowsView::Items).len());
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_thread_leaves_nothing_of_it_and_keeps_the_others() {
    let mut world = World::new(5).await;
    for _ in 0..120 {
        world.change().await;
    }
    let mut conn = world.connection();
    let tx = conn.transaction().unwrap();
    super::remove_thread(&tx, &world.threads[1]).unwrap();
    tx.execute(include_str!("delete_items_of_thread.sql"), ["second"])
        .unwrap();
    tx.commit().unwrap();
    assert_entries_match_items(&conn, "after removing the second thread");
}

#[test]
fn keys_order_a_thread_by_lane_and_position_and_stay_within_it() {
    let (first, second) = (ThreadId::from("first"), ThreadId::from("second"));
    let (first, second) = (
        NumberedThread::new(&first, 1),
        NumberedThread::new(&second, 2),
    );
    let last = POSITION_MASK.unsigned_abs();
    let ordered = [
        first.key(Lane::Visible, 1),
        first.key(Lane::Visible, last),
        first.key(Lane::Work, 1),
        first.key(Lane::Child, last),
        second.key(Lane::Visible, 1),
    ];
    assert!(ordered.is_sorted_by(|left, right| left < right));
    assert_eq!(first.key(Lane::Work, last).position(), last);
    let inside = |key: super::EntryKey, keys: super::key::KeysBetween| {
        keys.after < key.value() && key.value() < keys.before
    };
    let all = first.between(Lane::Visible, 0, i64::MAX);
    assert!(inside(ordered[0], all) && inside(ordered[1], all));
    assert!(!inside(ordered[2], all));
    let part = first.between(Lane::Visible, 1, POSITION_MASK);
    assert!(!inside(ordered[0], part) && !inside(ordered[1], part));
    assert!(
        ordered[..4]
            .iter()
            .all(|key| inside(*key, first.everything()))
    );
    assert!(!inside(ordered[4], first.everything()));
}

#[test]
#[should_panic(expected = "position 549755813888 in thread first fits 39 bits")]
fn a_position_too_large_for_its_key_names_itself() {
    let thread = ThreadId::from("first");
    let _key = NumberedThread::new(&thread, 1).key(Lane::Visible, 1 << 39);
}

fn drawn_samples() -> Vec<(Option<ActivityCategory>, Projection)> {
    let mut dice = Dice(0x5eed);
    let known = [ItemId::from("agent")];
    (0..160)
        .map(|index| {
            let item = Item {
                id: format!("item-{index}").into(),
                thread_id: "thread".into(),
                position: index + 1,
                seq: index + 1,
                run_id: None,
                parent_id: None,
                status: dice.pick(&[Status::Done, Status::Running, Status::AwaitingUser]),
                created_at: 0,
                updated_at: 0,
                kind: random_kind(&mut dice, &known),
            };
            (
                chain_member(&item),
                Projection::of(&item, &item.for_transcript().kind).unwrap(),
            )
        })
        .collect()
}

#[test]
fn a_changed_projection_comes_with_a_new_version() {
    let drawn: Vec<serde_json::Value> = drawn_samples()
        .into_iter()
        .map(|(category, shown)| {
            serde_json::json!({
                "category": category,
                "bytes": shown.bytes,
                "lines": shown.lines,
                "leaves": shown.leaves,
                "whole": shown.whole,
                "entry": from_body::<serde_json::Value>(&shown.entry).unwrap(),
            })
        })
        .collect();
    let recorded: serde_json::Value =
        serde_json::from_str(include_str!("projection.json")).unwrap();
    let current = serde_json::json!({ "version": VERSION, "drawn": drawn });
    assert!(
        recorded == current,
        "what an entry holds has changed: raise entries::VERSION, so stored entries are projected again, and record this in tests/entries/projection.json:\n{current}"
    );
}
