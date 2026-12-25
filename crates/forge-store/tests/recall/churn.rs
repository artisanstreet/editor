use super::{edited, forget_recall_index, grep, index_built, item, thread};
use artisan_api::{
    EngineId, ItemId, ItemKind, Output, Phase, Status, TextSearchQuery, ThreadId, ToolKind, now,
};
use forge_store::{NewItem, RecallIndex, RecallScope, SearchCursor, Store};

const WORDS: [&str; 10] = [
    "pelican",
    "Pelican",
    "scene",
    "bound",
    "SMØR",
    "Straße",
    "cafe\u{301}",
    "linker",
    "crashed",
    "\"quoted\"",
];
const THREADS: usize = 4;
const ITEMS_PER_THREAD: usize = 10;
const STEPS: usize = 400;
const CHECK_EVERY: usize = 40;

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).expect("31 bits fit in usize") % sides
    }

    fn word(&mut self) -> &'static str {
        WORDS[self.roll(WORDS.len())]
    }

    fn words(&mut self, most: usize) -> String {
        let count = self.roll(most + 1);
        let words: Vec<&str> = (0..count).map(|_| self.word()).collect();
        words.join(if self.roll(4) == 0 { "\n" } else { " " })
    }

    fn path(&mut self) -> String {
        let (folder, file) = (self.word(), self.word());
        match self.roll(3) {
            0 => format!("C:\\Work\\{folder}\\{file}.rs"),
            _ => format!("/work/{folder}/{file}.rs"),
        }
    }

    fn item(&mut self, thread: &ThreadId) -> NewItem {
        match self.roll(8) {
            0..=2 => item(
                thread,
                Status::Done,
                ItemKind::AssistantMessage {
                    text: self.words(6).into(),
                    phase: Phase::Final,
                },
            ),
            3 => {
                let paths: Vec<String> = (0..=self.roll(3)).map(|_| self.path()).collect();
                edited(thread, &paths)
            }
            _ => {
                let status = [Status::Running, Status::Done, Status::Failed][self.roll(3)];
                item(
                    thread,
                    status,
                    ItemKind::Tool {
                        tool: ToolKind::Shell {
                            command: self.words(3).into(),
                            cwd: None,
                            background: false,
                            watch: false,
                        },
                        title: None,
                        output: Some(Output::from_text(&self.words(8))),
                        exit_code: status.is_terminal().then_some(0),
                        approval: None,
                    },
                )
            }
        }
    }
}

struct Written {
    thread: ThreadId,
    items: Vec<ItemId>,
}

impl Written {
    async fn start(store: &Store) -> Self {
        Self {
            thread: thread(store, EngineId::Claude, "Churn").await,
            items: (0..ITEMS_PER_THREAD).map(|_| ItemId::new()).collect(),
        }
    }
}

async fn every_hit(store: &Store, query: &str, limit: u32) -> Vec<(ItemId, String)> {
    let mut found = Vec::new();
    let mut cursor: Option<SearchCursor> = None;
    loop {
        let page = store
            .recall_search(RecallScope::default(), query.into(), true, limit, cursor)
            .await
            .expect("search recall");
        found.extend(page.hits.into_iter().map(|hit| (hit.item_id, hit.snippet)));
        let Some(next) = page.next else {
            return found;
        };
        assert!(found.len() < 10_000, "search never finished");
        cursor = Some(
            next.to_string()
                .parse()
                .expect("a cursor reads back from its text"),
        );
    }
}

async fn answers(store: &Store) -> Vec<String> {
    let mut answers = Vec::new();
    for query in [
        "pelican",
        "scene bound",
        "smør",
        "linker crashed",
        "sm",
        "\"quoted\"",
    ] {
        answers.push(format!("{query}: {:?}", every_hit(store, query, 3).await));
        let messages = store
            .text_search(TextSearchQuery {
                query: query.into(),
                limit: None,
            })
            .await
            .expect("search the messages");
        answers.push(format!("{query} in messages: {:?}", messages.hits));
    }
    let lines = store
        .recall_grep(RecallScope::default(), grep("crashed", true, 500))
        .await
        .expect("grep recall");
    answers.push(format!("{:?}", lines.matches));
    let files = store
        .discover_file_activity(None, vec!["pelican".into()], true, None, 200)
        .await
        .expect("find file activity");
    answers.push(format!("{:?}", files.activity));
    answers
}

#[tokio::test(flavor = "multi_thread")]
async fn search_after_any_history_of_saves_and_removals_answers_like_a_fresh_index() {
    for seed in [0x9E37_79B9_7F4A_7C15, 0xD1B5_4A32_D192_ED03, 7] {
        let mut dice = Dice(seed);
        let dir = tempfile::tempdir().expect("create the test's temporary directory");
        let store = Store::open(dir.path()).expect("open the store");
        assert_eq!(index_built(&store).await, RecallIndex::Built);
        let mut written = Vec::with_capacity(THREADS);
        for _ in 0..THREADS {
            written.push(Written::start(&store).await);
        }
        let beside = rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
            .expect("open the database beside the store");
        let sound = |step: usize| {
            beside
                .execute_batch(include_str!("integrity.sql"))
                .unwrap_or_else(|error| {
                    panic!("the search indexes differ from their text after step {step} of seed {seed:#x}: {error}")
                });
        };
        let mut removals = 0;
        for step in 0..STEPS {
            let chosen = dice.roll(THREADS);
            if dice.roll(25) == 0 {
                let kept = written
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index != chosen)
                    .map(|(_, kept)| kept.thread.clone())
                    .collect();
                let removed = store
                    .remove_inactive_threads(now() + 60_000, kept, usize::MAX)
                    .await
                    .expect("remove a thread");
                if !removed.is_empty() {
                    removals += 1;
                    written[chosen] = Written::start(&store).await;
                }
            } else {
                let owner = &written[chosen];
                let saved = NewItem {
                    id: owner.items[dice.roll(ITEMS_PER_THREAD)].clone(),
                    ..dice.item(&owner.thread)
                };
                store.upsert_item(saved).await.unwrap_or_else(|error| {
                    panic!(
                        "save step {step} of seed {seed:#x}: {}",
                        diagnostics::chain(&error)
                    )
                });
            }
            if step % CHECK_EVERY == 0 {
                sound(step);
            }
        }
        sound(STEPS);
        assert!(removals > 0, "seed {seed:#x} removed no thread");
        drop(store);
        let store = Store::open(dir.path()).expect("reopen, which settles the running calls");
        sound(STEPS + 1);
        let kept = answers(&store).await;
        drop(beside);
        drop(store);
        forget_recall_index(dir.path());
        let rebuilt = Store::open(dir.path()).expect("start with a fresh index");
        assert_eq!(index_built(&rebuilt).await, RecallIndex::Built);

        assert_eq!(kept, answers(&rebuilt).await, "seed {seed:#x}");
    }
}
