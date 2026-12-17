use crate::conversation::adapter::Action;
use crate::conversation::controller::Conversation;
use crate::conversation::presentation::{MarkdownOwners, PresentationScope};
use crate::conversation::stored::StoredConversation;
use crate::conversation::view::factory::{RowFactory, RowServiceParts, RowServices, WorkResources};
use crate::conversation::view::motion::RowMotion;
use crate::conversation::view::reveal::{MountedReveals, RevealSync};
use crate::conversation::view::row_cache::RowCache;
use crate::conversation::view::status::StatusShimmers;
use crate::conversation::view::transcript::layout_batched_list;
use aqua::UiApp;
use aqua_text::document::{SelectionDocumentId, SelectionSourceId};
use editor_core::{Core, CoreEvent};
use editor_ui::theme::{ArtisanTheme, ThemeMode};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use test_support::editor::ui::{click, mount, painted_texts};
use test_support::wait::{LIVENESS, wait_until};

fn transcript_app() -> UiApp {
    let fonts = aqua_text::SharedFonts::new();
    editor_ui::fonts::register_bundled_fonts(&fonts);
    let mut app = UiApp::new(fonts, aqua_text::SharedRuns::new());
    app.set_viewport(900.0, 700.0, 1.0);
    app
}

pub(crate) struct Transcript {
    app: UiApp,
    scope: PresentationScope,
    markdown: Rc<RefCell<MarkdownOwners>>,
    reveals: Rc<RefCell<MountedReveals>>,
    rows: Rc<RefCell<RowCache>>,
    statuses: Rc<RefCell<StatusShimmers>>,
    motion: Rc<RefCell<RowMotion>>,
    next_source: Rc<Cell<u64>>,
    dispatched: Rc<RefCell<Vec<Action>>>,
    code: Rc<RefCell<Vec<editor_ui::code_copy::CopyEffect>>>,
    stored: Rc<RefCell<StoredConversation>>,
}

impl Transcript {
    pub(crate) fn open(conversation: &Conversation, core: &Core) -> Self {
        let scope =
            PresentationScope::capture(conversation, core).expect("the open thread has a scope");
        let mut app = transcript_app();
        let markdown = Rc::new(RefCell::new(MarkdownOwners::new(SelectionDocumentId(1))));
        markdown.borrow_mut().rebind(&mut app, Some(scope.clone()));
        Self {
            app,
            scope,
            markdown,
            reveals: Rc::new(RefCell::new(MountedReveals::default())),
            rows: Rc::new(RefCell::new(RowCache::default())),
            statuses: Rc::new(RefCell::new(StatusShimmers::default())),
            motion: Rc::new(RefCell::new(RowMotion::default())),
            next_source: Rc::new(Cell::new(0)),
            dispatched: Rc::default(),
            code: Rc::default(),
            stored: Rc::default(),
        }
    }

    pub(crate) fn with_stored(mut self, stored: Rc<RefCell<StoredConversation>>) -> Self {
        self.stored = stored;
        self
    }

    pub(crate) fn markdown(&self) -> &Rc<RefCell<MarkdownOwners>> {
        &self.markdown
    }

    pub(crate) fn render(&mut self, conversation: &mut Conversation, core: &Core) -> RevealSync {
        self.render_at(conversation, core, std::time::Instant::now())
    }

    pub(crate) fn render_at(
        &mut self,
        conversation: &mut Conversation,
        core: &Core,
        now: std::time::Instant,
    ) -> RevealSync {
        let services = RowServices::new(
            &self.scope,
            RowServiceParts {
                provider: core
                    .source_provider(&self.scope.host, self.scope.instance)
                    .expect("the stub host is connected"),
                document: SelectionDocumentId(1),
                on_source: Rc::new(|_| {}),
                stored: Rc::clone(&self.stored),
                images: core
                    .host_if_instance(&self.scope.host, self.scope.instance)
                    .expect("the stub host is connected")
                    .blob_images(),
                scale: 1.0,
                on_blob: Rc::new(|_, _, _| {}),
            },
        )
        .expect("the open thread's own host serves its rows");
        let next_source = Rc::clone(&self.next_source);
        let dispatched = Rc::clone(&self.dispatched);
        let code_actions = Rc::clone(&self.code);
        let factory = Rc::new(
            RowFactory::new(
                Vec::new(),
                self.scope.clone(),
                Rc::clone(&self.markdown),
                Rc::clone(&self.statuses),
                ArtisanTheme::for_mode(ThemeMode::Dark),
                true,
                now,
                Rc::new(move || {
                    next_source.set(next_source.get() + 1);
                    SelectionSourceId(next_source.get())
                }),
                Rc::new(|| {}),
                Rc::new(|_| {}),
                Rc::new(|_| {}),
                Rc::new(move |action| code_actions.borrow_mut().push(action)),
                Rc::new(move |action| dispatched.borrow_mut().push(action)),
                WorkResources {
                    motion: Rc::clone(&self.motion),
                    names: HashMap::new(),
                    seconds: 0.0,
                    timestamp: 0,
                },
                services,
            )
            .with_row_cache(Rc::clone(&self.rows))
            .with_lazy_rows(conversation, core, None)
            .expect("the open thread has rows")
            .with_reveals(conversation, core, Rc::clone(&self.reveals), false)
            .expect("the open thread is current")
            .with_media(Rc::new(|_, _| None)),
        );
        let revisions = Rc::clone(&factory);
        self.app = transcript_app();
        mount(
            &mut self.app,
            layout_batched_list(
                conversation,
                24.0,
                factory.layout_callback(),
                Rc::new(move |index, key| revisions.revision(index, key)),
                Rc::new(|_| {}),
                Rc::new(|_, _| 24.0),
            ),
        );
        self.app
            .build_frame()
            .expect("every row of the open thread mounts");
        factory.sync_reveals(&mut self.app, conversation, core)
    }

    pub(crate) fn texts(&self) -> Vec<String> {
        painted_texts(&self.app)
    }

    pub(crate) fn text_bounds(&self, text: &str) -> Vec<aqua_core::Rect> {
        self.app
            .tree()
            .traverse()
            .into_iter()
            .filter(|node| {
                matches!(
                    &self.app.tree().get(*node).map(|record| &record.kind),
                    Some(aqua_ui::tree::NodeKind::Text(content)) if content.text() == text
                )
            })
            .filter_map(|node| self.app.tree().visual_rect(node))
            .collect()
    }

    pub(crate) fn glyphs_in(&self, text: &str) -> usize {
        self.app
            .tree()
            .traverse()
            .into_iter()
            .filter_map(|node| {
                let aqua_ui::tree::NodeKind::Text(content) = &self.app.tree().get(node)?.kind
                else {
                    return None;
                };
                (content.text() == text).then_some(content.inline_paints.len())
            })
            .sum()
    }

    pub(crate) fn shows_selector(&self, selector: &str) -> bool {
        self.app.tree().traverse().into_iter().any(|node| {
            self.app
                .tree()
                .get(node)
                .is_some_and(|record| record.debug_selector.as_deref() == Some(selector))
        })
    }

    pub(crate) fn shows_key(&self, key: &str) -> bool {
        self.app
            .tree()
            .find_by_key(aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key)))
            .is_some()
    }

    pub(crate) fn selector_bounds(&self, selector: &str) -> Option<aqua_core::Rect> {
        self.app
            .tree()
            .visual_rect(self.app.find_debug_selector(selector)?)
    }

    pub(crate) fn painted_message_tails(&mut self) -> Vec<aqua_core::Rect> {
        use aqua_core::{
            DisplayItem,
            vector::{PathCommand, PathPaint},
        };
        self.app
            .tree_mut()
            .emit_scene()
            .into_iter()
            .filter_map(|(_, item)| {
                let DisplayItem::VectorPath {
                    path,
                    transformed_window_logical_bounds,
                } = item
                else {
                    return None;
                };
                (matches!(path.style, PathPaint::Fill { .. })
                    && path
                        .commands_local
                        .iter()
                        .any(|command| matches!(command, PathCommand::Cubic { .. })))
                .then_some(transformed_window_logical_bounds)
            })
            .collect()
    }

    pub(crate) fn shows_key(&self, key: &str) -> bool {
        let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key));
        let tree = self.app.tree();
        tree.traverse().into_iter().any(|node| {
            tree.get(node)
                .is_some_and(|record| record.key == Some(hash))
        })
    }

    pub(crate) fn click(&mut self, key: &str) -> Vec<Action> {
        click(&mut self.app, key);
        std::mem::take(&mut *self.dispatched.borrow_mut())
    }

    pub(crate) fn click_code(&mut self, key: &str) -> Vec<editor_ui::code_copy::CopyEffect> {
        click(&mut self.app, key);
        std::mem::take(&mut *self.code.borrow_mut())
    }
}

pub(crate) fn deliver(
    core: &mut Core,
    conversation: &mut Conversation,
    what: &str,
    done: impl Fn(&CoreEvent) -> bool,
) {
    wait_until(what, LIVENESS, || {
        let mut delivered = false;
        core.drain_with(|core, event| {
            delivered |= done(&event);
            conversation.core_event(core, &event, false);
        });
        delivered
    });
}
