use super::sidebar::{connect_live, forge_with, shown_threads, thread, work_project};
use aqua_ui::collection_runtime::{
    Change, CollectionError, CollectionLayout, CollectionPreparedWithBatches, CollectionRole,
    CollectionRow, CollectionSnapshot, CollectionSource, PreparedCollectionRow, RowHeight,
};
use aqua_ui::element::{Element, Key};
use artisan_api::{Event, ProjectId, State};
use editor_aqua::core::Core;
use editor_aqua::sidebar::controller::Sidebar;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

struct CountedSource {
    source: Rc<dyn CollectionSource>,
    touched: Rc<Cell<usize>>,
}

impl CountedSource {
    fn row_source(&self) -> &dyn CollectionSource {
        self.touched.set(self.touched.get() + 1);
        self.source.as_ref()
    }
}

impl CollectionSource for CountedSource {
    fn len(&self) -> usize {
        self.source.len()
    }
    fn stable_indexed(&self) -> bool {
        self.source.stable_indexed()
    }
    fn width_sensitive(&self) -> bool {
        self.source.width_sensitive()
    }
    fn width_class(&self, width: f32) -> u32 {
        self.source.width_class(width)
    }
    fn key(&self, index: usize) -> Key {
        self.row_source().key(index)
    }
    fn row_key(&self, index: usize) -> u64 {
        self.row_source().row_key(index)
    }
    fn row_revision(&self, index: usize) -> Option<u64> {
        self.row_source().row_revision(index)
    }
    fn row_height(&self, index: usize) -> Option<RowHeight> {
        self.row_source().row_height(index)
    }
    fn snapshot(&self) -> Option<CollectionSnapshot> {
        self.source.snapshot()
    }
    fn changes_since(&self, revision: u64) -> Option<Vec<Change>> {
        self.source.changes_since(revision)
    }
    fn layout(&self, available_width: f32) -> CollectionLayout {
        self.source.layout(available_width)
    }
    fn row(&self, index: usize, layout: &CollectionLayout) -> Element {
        self.row_source().row(index, layout)
    }
    fn prepare_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<PreparedCollectionRow, CollectionError> {
        self.row_source().prepare_row(index, layout)
    }
    fn prepare_row_with_batches(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<CollectionPreparedWithBatches, CollectionError> {
        self.row_source().prepare_row_with_batches(index, layout)
    }
    fn mount_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<CollectionRow, CollectionError> {
        self.row_source().mount_row(index, layout)
    }
    fn probe_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<Element, CollectionError> {
        self.row_source().probe_row(index, layout)
    }
    fn header(&self, layout: &CollectionLayout) -> Option<Element> {
        self.source.header(layout)
    }
    fn role(&self) -> CollectionRole {
        self.source.role()
    }
    fn validate(&self) -> Result<(), CollectionError> {
        self.source.validate()
    }
}

fn counted_list(sidebar: &Sidebar, core: &Core, touched: &Rc<Cell<usize>>) -> Element {
    let mut list = editor_aqua::sidebar::view::thread_list(
        sidebar,
        core,
        &editor_aqua::ui::theme::ArtisanTheme::resolved(),
        shown_threads(sidebar, core),
        Rc::new(|_| {}),
    )
    .expect("the active computer has a list");
    list.source = Rc::new(CountedSource {
        source: Rc::clone(&list.source),
        touched: Rc::clone(touched),
    });
    let height = list
        .initial_height
        .take()
        .expect("the list knows its row heights");
    let touched = Rc::clone(touched);
    list.initial_height = Some(Rc::new(move |index| {
        touched.set(touched.get() + 1);
        height(index)
    }));
    Element::collection(list)
}

fn rows_touched_by_a_move(count: u64) -> usize {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_support::editor::core::test_core(&directory.path().join("editor"));
    let project = ProjectId::new();
    let threads: Vec<_> = (1..=count)
        .map(|seq| artisan_api::Thread {
            read_seq: 0,
            ..thread(&project, seq, 0)
        })
        .collect();
    let mut moved = threads[threads.len() / 2].clone();
    moved.prompted_at = moved.prompted_at.map(|at| at + 1);
    let forge = forge_with(State {
        projects: vec![work_project(&project, 1, false)],
        threads,
        ..test_support::editor::forge::empty_state()
    });
    let config = test_support::editor::core::stub_host("desk", "Desk", &forge);
    connect_live(&mut core, &config);
    core.navigate(editor_aqua::core::Screen::NewThread {
        host: config.id,
        project: None,
    });
    let mut sidebar = Sidebar::new();
    sidebar.sync(&core, 0);
    assert_eq!(sidebar.lists.inbox.iter().count() as u64, count);

    let touched = Rc::new(Cell::new(0));
    let mut app =
        test_support::editor::ui::mounted(280.0, 700.0, counted_list(&sidebar, &core, &touched));
    app.build_frame().expect("draw the list");
    let id = moved.id.clone();
    forge.publish(Event::Thread { thread: moved });
    test_support::wait::wait_until("the thread on top", Duration::from_secs(10), || {
        core.drain_with(|_, _| {});
        sidebar.drain(&mut core, 0);
        sidebar.lists.inbox.iter().next().map(|row| &row.id) == Some(&id)
    });
    touched.set(0);
    app.refresh(vec![counted_list(&sidebar, &core, &touched)])
        .expect("draw the moved thread");
    app.build_frame().expect("lay out the moved thread");
    touched.get()
}

#[test]
fn a_thread_that_moves_to_the_top_touches_as_many_rows_in_a_long_list_as_in_a_short_one() {
    let short = rows_touched_by_a_move(100);
    assert!(short > 0, "the moved thread is drawn");
    assert_eq!(rows_touched_by_a_move(5_000), short);
}
