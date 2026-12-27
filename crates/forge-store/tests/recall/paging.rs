use super::{item, said, thread};
use artisan_api::{EngineId, ItemId, ItemKind, Output, Status, ThreadId, ToolKind};
use forge_store::{NewItem, RecallScope, SearchCursor, Store};
use std::collections::BTreeMap;

const MATCHES: usize = 30;
const EDITED_PAGES: usize = 14;

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).expect("31 bits fit in usize") % sides
    }

    fn matching_text(&mut self) -> String {
        format!(
            "{}{}{}",
            "grey ".repeat(1 + self.roll(4)),
            "heron ".repeat(1 + self.roll(4)),
            "by the water ".repeat(self.roll(12)),
        )
    }

    fn matching(&mut self, thread: &ThreadId) -> NewItem {
        match self.roll(4) {
            0 => {
                let output = self.matching_text();
                called(thread, "cargo build", &output)
            }
            1 => {
                let command = self.matching_text();
                called(thread, &command, "done")
            }
            _ => said(thread, &self.matching_text()),
        }
    }

    fn rewritten(&mut self, thread: &ThreadId, id: &ItemId) -> NewItem {
        let text = match self.roll(4) {
            0 => format!(
                "grey heron {}",
                "and the reply streams on ".repeat(20 + self.roll(60))
            ),
            1 => "grey heron".to_owned(),
            2 => "grey heron ".repeat(10 + self.roll(30)),
            _ => "nothing to see here".to_owned(),
        };
        NewItem {
            id: id.clone(),
            ..said(thread, &text)
        }
    }
}

fn called(thread: &ThreadId, command: &str, output: &str) -> NewItem {
    item(
        thread,
        Status::Done,
        ItemKind::Tool {
            tool: ToolKind::Shell {
                command: command.into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: Some(Output::from_text(output)),
            exit_code: Some(0),
            approval: None,
        },
    )
}

async fn save(store: &Store, new: NewItem) -> ItemId {
    store.upsert_item(new).await.expect("save an item").id
}

#[tokio::test]
async fn ranked_snippets_match_smaller_pages_across_interleaved_threads() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let home = thread(&store, EngineId::Claude, "Wetlands").await;
    let other = thread(&store, EngineId::Codex, "Unrelated").await;
    for i in 0..17 {
        let text = if i % 3 == 0 {
            format!("grey heron {i}")
        } else {
            format!("a heron flying in the grey sky {i}")
        };
        save(&store, said(&home, &text)).await;
        save(&store, said(&other, "grey heron")).await;
    }
    let search = |limit, cursor| {
        store.recall_search(
            RecallScope {
                thread: Some(home.clone()),
                ..RecallScope::default()
            },
            "grey heron".into(),
            false,
            limit,
            cursor,
        )
    };
    let page = search(12, None).await.unwrap();
    let mut expected = Vec::new();
    let mut cursor = None;
    for _ in 0..4 {
        let small = search(3, cursor).await.unwrap();
        expected.extend(small.hits);
        cursor = small.next;
    }
    assert_eq!(page.hits.len(), 12);
    assert_eq!(page.hits, expected);
    assert_eq!(page.next, cursor);
    let rest = search(12, page.next).await.unwrap();
    assert_eq!(rest.hits.len(), 5);
    assert!(rest.next.is_none());
}

#[tokio::test]
async fn search_resumes_on_either_side_of_the_boundary_between_text_and_output() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let home = thread(&store, EngineId::Claude, "Wetlands").await;
    for text in ["grey heron qx", "another grey heron qx"] {
        save(&store, said(&home, text)).await;
        save(&store, called(&home, "watch", text)).await;
    }
    for query in ["grey heron", "qx"] {
        let search = |output, limit, cursor| {
            store.recall_search(RecallScope::default(), query.into(), output, limit, cursor)
        };
        let all = search(true, 4, None).await.unwrap();
        assert_eq!(all.hits.len(), 4);
        assert!(all.next.is_none());
        let text = search(false, 2, None).await.unwrap();
        assert_eq!(text.hits, all.hits[..2]);
        assert!(text.next.is_none());
        for limit in [2, 3] {
            let first = search(true, limit, None).await.unwrap();
            let after = first.next.expect("the output still has matches");
            assert_eq!(matches!(after, SearchCursor::Text(_)), limit == 2);
            let second = search(true, limit, Some(after)).await.unwrap();
            assert!(second.next.is_none());
            assert_eq!([first.hits, second.hits].concat(), all.hits);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hit_that_stays_as_it_is_comes_back_exactly_once_whatever_else_changes_between_pages() {
    for seed in 1..=6_u64 {
        for query in ["grey heron", "heron", "gr"] {
            let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let dir = tempfile::tempdir().expect("create the test's temporary directory");
            let store = Store::open(dir.path()).expect("open the store");
            let home = thread(&store, EngineId::Claude, "Herons").await;
            let mut returned = BTreeMap::new();
            for _ in 0..MATCHES {
                returned.insert(save(&store, dice.matching(&home)).await, 0_usize);
                let filler = format!("filler {}", "weather ".repeat(dice.roll(9)));
                save(&store, said(&home, &filler)).await;
            }
            let mut cursor: Option<SearchCursor> = None;
            let mut pages = 0;
            loop {
                let page = store
                    .recall_search(RecallScope::default(), query.into(), true, 3, cursor)
                    .await
                    .expect("search recall");
                pages += 1;
                assert!(pages < 200, "seed {seed}, {query}: search never finished");
                for hit in &page.hits {
                    if let Some(times) = returned.get_mut(&hit.item_id) {
                        *times += 1;
                    }
                }
                let Some(next) = page.next else { break };
                cursor = Some(next.to_string().parse().expect("the cursor reads back"));
                if pages > EDITED_PAGES {
                    continue;
                }
                let last = page.hits.last().expect("a page with a next one has hits");
                if dice.roll(3) > 0 {
                    returned.remove(&last.item_id);
                    save(&store, dice.rewritten(&home, &last.item_id)).await;
                }
                if dice.roll(4) == 0 {
                    let chosen = dice.roll(returned.len());
                    let other = returned.keys().nth(chosen).cloned();
                    if let Some(other) = other {
                        returned.remove(&other);
                        save(&store, dice.rewritten(&home, &other)).await;
                    }
                }
                for _ in 0..dice.roll(5) {
                    let added = match dice.roll(3) {
                        0 => dice.matching(&home),
                        1 => said(&home, &"heron over the hill ".repeat(1 + dice.roll(40))),
                        _ => said(&home, &"weather ".repeat(1 + dice.roll(200))),
                    };
                    save(&store, added).await;
                }
            }
            assert!(returned.len() > 5, "seed {seed} left hits untouched");
            assert!(
                returned.values().all(|times| *times == 1),
                "seed {seed}, {query}: {returned:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_growing_reply_at_the_end_of_a_page_hides_none_of_the_hits_after_it() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let home = thread(&store, EngineId::Claude, "Herons").await;
    let mut unread = std::collections::BTreeSet::new();
    for number in 0..12 {
        let text = format!("the grey heron waits {}", "by the water ".repeat(number));
        unread.insert(save(&store, said(&home, &text)).await);
    }
    let mut cursor = None;
    loop {
        let page = store
            .recall_search(
                RecallScope::default(),
                "grey heron".into(),
                false,
                2,
                cursor,
            )
            .await
            .expect("search recall");
        for hit in &page.hits {
            unread.remove(&hit.item_id);
        }
        let Some(next) = page.next else { break };
        let streaming = page.hits.last().expect("a page with a next one has hits");
        let grown = format!(
            "the grey heron waits {}",
            "and the reply streams on ".repeat(60)
        );
        let grown = NewItem {
            id: streaming.item_id.clone(),
            ..said(&home, &grown)
        };
        save(&store, grown).await;
        cursor = Some(next);
    }
    assert!(unread.is_empty(), "never returned: {unread:?}");
}

#[test]
fn a_cursor_from_before_the_upgrade_is_refused_instead_of_read_as_a_row() {
    for cursor in ["text:30", "output:30"] {
        let refused = cursor
            .parse::<SearchCursor>()
            .expect_err("an offset is not a position");
        assert!(
            refused.to_string().contains("not a search cursor"),
            "{refused}"
        );
    }
}

#[tokio::test]
async fn a_cursor_used_with_another_query_says_so() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let home = thread(&store, EngineId::Claude, "Herons").await;
    for _ in 0..3 {
        save(&store, said(&home, "the grey heron waits")).await;
    }
    let search = |query: &str, cursor| {
        store.recall_search(RecallScope::default(), query.into(), false, 1, cursor)
    };
    let cursor = search("grey heron", None)
        .await
        .expect("search recall")
        .next;

    for query in ["heron", "he"] {
        let refused = search(query, cursor.clone())
            .await
            .expect_err("the cursor holds another query's ranking");
        assert!(
            diagnostics::chain(&refused).contains("belongs to another query"),
            "{}",
            diagnostics::chain(&refused)
        );
    }
}
