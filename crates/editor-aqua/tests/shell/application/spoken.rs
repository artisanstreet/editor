use aqua::Application;
use aqua::prelude::ObservedWindowState;
use artisan_api::{Item, ItemsPage, ThreadId};
use editor_aqua::conversation::fold::{Row, Slot};
use editor_aqua::conversation::viewport::Fetch;
use editor_aqua::core::EditorFiles;
use editor_aqua::shell::application::{SectionViews, ShellApplication};
use editor_aqua::shell::root::RootViews;
use test_support::editor::shell::{Motion, ThreadShell};
use test_support::items::{assistant_reply, item};

const GERMAN: &str = "Der Parser zerlegt den Text in einzelne Wörter und baut daraus einen Baum.";
const ENGLISH: &str = "The parser splits the text into separate words and builds a tree from them.";

struct Reader {
    app: ShellApplication<RootViews>,
    window: ObservedWindowState,
    thread: ThreadId,
    seq: u64,
    _directory: tempfile::TempDir,
}

impl Reader {
    fn open() -> Self {
        let mut opened = ThreadShell::open("spoken-host", "spoken-thread", Motion::Reduced);
        let window = opened.window("spoken");
        let ThreadShell {
            shell,
            resources,
            thread,
            directory,
            ..
        } = opened;
        let mut app = ShellApplication::new(
            EditorFiles {
                dir: directory.path().join("editor"),
            },
            resources,
            RootViews::default(),
        );
        app.shell = shell;
        app.shell
            .entry
            .workspace_mut()
            .expect("a signed-in shell on a thread shows a workspace")
            .conversation_mut()
            .view
            .as_mut()
            .expect("an open thread has a view")
            .apply_page(
                Fetch::Tail,
                ItemsPage {
                    items: Vec::new(),
                    runs: Vec::new(),
                    more: false,
                    work: Vec::new(),
                },
            );
        Self {
            app,
            window,
            thread,
            seq: 0,
            _directory: directory,
        }
    }

    fn reply(&mut self, text: &str) {
        self.seq += 1;
        let reply = Item {
            position: 1,
            ..item(
                "spoken-reply",
                self.thread.clone(),
                self.seq,
                assistant_reply(text),
            )
        };
        let conversation = self
            .app
            .shell
            .entry
            .workspace_mut()
            .expect("a signed-in shell on a thread shows a workspace")
            .conversation_mut();
        let row = Row::Text {
            id: reply.id.clone(),
            slot: Slot::Prose,
            block: 0,
            run: None,
        };
        assert!(
            conversation
                .view
                .as_mut()
                .expect("an open thread has a view")
                .apply_item(reply, None)
        );
        let rows = conversation.rows.make_mut();
        rows.clear();
        rows.push((row, self.seq));
        conversation.landing = None;
        let ui = self.app.ui.ui_mut();
        let element = self
            .app
            .views
            .build(&mut self.app.shell, ui, &self.window)
            .unwrap();
        if self.app.mounted {
            ui.refresh(vec![element]).unwrap();
        } else {
            ui.mount(|_| element).unwrap();
            self.app.mounted = true;
        }
        let now = aqua::Instant::ZERO;
        self.app.prepare_accessibility(&self.window, now);
        self.app.build_scene(&self.window, now);
    }

    fn language(&self, text: &str) -> Option<String> {
        let (_, _, nodes) = self
            .app
            .a11y_nodes_for(self.window.id)
            .expect("editor semantic tree");
        assert!(
            nodes
                .iter()
                .all(|node| node.semantic.language.as_deref() != Some("und")),
            "no paragraph is announced in an undetermined language"
        );
        nodes
            .into_iter()
            .find(|node| node.semantic.label == text)
            .unwrap_or_else(|| panic!("{text:?} is in the tree"))
            .semantic
            .language
    }
}

#[test]
fn assistive_tech_hears_a_reply_in_the_language_it_is_written_in() {
    let mut reader = Reader::open();
    reader.reply(GERMAN);
    assert_eq!(reader.language(GERMAN).as_deref(), Some("de"));
    assert_eq!(reader.language(GERMAN).as_deref(), Some("de"));
    reader.reply(ENGLISH);
    assert_eq!(reader.language(ENGLISH).as_deref(), Some("en"));
}
