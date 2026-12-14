use super::ShellApplication;
use crate::core::{AccountPhase, Core, EditorFiles};
use crate::shell::host::ShellResources;
use crate::shell::root::RootViews;
use crate::ui::media::image::{ImageError, Images};
use crate::ui::media::source::{MediaFailure, MediaFetcher, MediaLoadError, MediaSource};
use aqua::images::ImageHandle;
use aqua::prelude::{AquaWindowId, ObservedWindowState, WindowOptions};
use aqua::{Aqua, AquaConfig};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Instant;
use test_support::wait::LIVENESS;

const SHELL_THREAD: &str = "idle-wakes-shell";
const IDLE_WAKES: usize = 5;
const NOTIFICATION_BATCH: usize = 1024;

fn settled(core: &Core) -> bool {
    let account = core.account();
    core.pending_work() == 0
        && !account.reading_local_forge()
        && matches!(
            account.phase(),
            AccountPhase::Authenticated { verified: true, .. }
        )
}

struct Harness {
    aqua: Aqua,
    app: ShellApplication<RootViews>,
    id: AquaWindowId,
    posts: mpsc::Receiver<()>,
}

impl Harness {
    fn start() -> (Self, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let files = EditorFiles {
            dir: directory.path().to_owned(),
        };
        let resources = ShellResources::new(1.0).unwrap();
        let mut app = ShellApplication::new(files.clone(), resources, RootViews::default());
        let mut core = test_support::editor::core::test_core(&files.dir);
        core.set_image_assets(app.shell.images().clone());
        app.shell.core = core;
        app.shell.entry.sync(&app.shell.core);
        let mut aqua = Aqua::new(AquaConfig {
            headless: true,
            ..AquaConfig::default()
        })
        .unwrap();
        let (posted, posts) = mpsc::channel();
        aqua.inbox()
            .set_waker(Some(Arc::new(move || match posted.send(()) {
                Ok(()) | Err(mpsc::SendError(())) => {}
            })));
        let id = AquaWindowId::new(1).unwrap();
        let mut size = WindowOptions::default().inner_size;
        size.width = 800.0;
        size.height = 600.0;
        aqua.add_headless_window(ObservedWindowState::new(id, "test".into(), size));
        aqua.dispatch_start(&mut app, id);
        let harness = Self {
            aqua,
            app,
            id,
            posts,
        };
        (harness, directory)
    }

    fn pump_until<T>(&mut self, what: &str, mut ready: impl FnMut(&mut Self) -> Option<T>) -> T {
        let deadline = Instant::now() + LIVENESS;
        loop {
            if let Some(value) = ready(self) {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "timed out after {LIVENESS:?} waiting for {what}"
            );
            let left = deadline.saturating_duration_since(Instant::now());
            self.posts.recv_timeout(left).unwrap_or_else(|error| {
                panic!("nothing woke the window while waiting for {what}: {error}")
            });
            self.posts
                .try_iter()
                .take(NOTIFICATION_BATCH)
                .for_each(drop);
            self.aqua.pump_inbox(&mut self.app);
        }
    }

    fn load(&mut self, images: &Images, fetcher: &MediaFetcher, shade: u8) -> ImageHandle {
        let source = MediaSource::from(test_support::editor::forge::png_data_url(shade));
        let wake: aqua::mailbox::Wake = Arc::new(|| {});
        let loaded: Result<ImageHandle, ImageError> =
            self.pump_until(&format!("the image of shade {shade} to load"), |_| {
                images.request(
                    fetcher,
                    &source,
                    "pixel",
                    artisan_api::ImageSize::Original,
                    u64::from(shade),
                    Arc::clone(&wake),
                )
            });
        loaded
            .unwrap_or_else(|error| panic!("the image of shade {shade} failed to load: {error:?}"))
    }
}

fn idle_shell_after_loading_images() {
    let (mut harness, _directory) = Harness::start();
    harness.pump_until("the core to settle", |harness| {
        settled(&harness.app.shell.core).then_some(())
    });
    let images = Rc::clone(
        &harness
            .app
            .shell
            .entry
            .workspace()
            .expect("a signed-in shell shows a workspace")
            .images,
    );
    let fetcher = MediaFetcher::new("idle-wakes", |_| {
        Box::pin(async { Err(MediaLoadError::Fetch(MediaFailure::Missing)) })
    })
    .owned_by(&[1], 1);
    harness.load(&images, &fetcher, 10);
    let inbox = harness.aqua.inbox();
    inbox.account_posts(true);
    inbox.take_post_counts();
    let here = format!("{SHELL_THREAD}#");
    let loops = (0..IDLE_WAKES)
        .map(|_| {
            harness.aqua.dispatch_wake(&mut harness.app, harness.id);
            inbox
                .take_post_counts()
                .into_keys()
                .filter(|(_, poster)| poster.starts_with(&here))
                .collect::<BTreeSet<_>>()
        })
        .reduce(|looping, posted| looping.intersection(&posted).cloned().collect())
        .expect("invariant: at least one idle wake is dispatched");
    assert!(
        loops.is_empty(),
        "every idle wake woke the window again: {loops:?}"
    );
    harness.aqua.pump_inbox(&mut harness.app);
    harness.load(&images, &fetcher, 20);
}

#[test]
fn idle_wakes_after_an_image_load_do_not_rebind_a_mailbox_awake() {
    std::thread::Builder::new()
        .name(SHELL_THREAD.to_owned())
        .spawn(idle_shell_after_loading_images)
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

#[test]
fn the_remote_folder_list_replaces_loading_without_another_input() {
    use crate::core::{Screen, runtime::runtime};
    use crate::sidebar::{controller::Sidebar, view::FOLDER_SCROLL};
    use test_support::editor::{
        core::{connect, stub_host},
        forge::{StubForge, empty_state},
    };

    let (mut harness, _directory) = Harness::start();
    harness.pump_until("the core to settle", |harness| {
        settled(&harness.app.shell.core).then_some(())
    });
    let forge = runtime().block_on(StubForge::serve(empty_state(), axum::Router::new()));
    let config = stub_host("studio", "Studio", &forge);
    connect(&mut harness.app.shell.core, &config);
    harness.pump_until("a live computer", |harness| {
        harness
            .app
            .shell
            .core
            .host(&config.id)
            .filter(|host| host.is_live())
            .map(|_| ())
    });
    harness.app.shell.navigate(Screen::NewThread {
        host: config.id,
        project: None,
    });
    harness.aqua.dispatch_wake(&mut harness.app, harness.id);
    harness.aqua.dispatch_window_requests(&mut harness.app);
    harness
        .aqua
        .draw_ready(&mut harness.app, harness.aqua.clock());
    harness
        .aqua
        .dispatch_frame_completed(&mut harness.app, harness.id, 1);
    harness.app.ui.ui_mut().build_frame().unwrap();
    let shell = &mut harness.app.shell;
    let sidebar = &mut shell.entry.workspace_mut().unwrap().sidebar;
    *sidebar = Sidebar::new(true);
    sidebar.sync(&shell.core, 0);
    sidebar.add_project(&shell.core);
    harness.aqua.dispatch_wake(&mut harness.app, harness.id);
    harness.app.ui.ui_mut().build_frame().unwrap();
    assert!(
        harness.app.ui.ui().host().service().topmost().is_some(),
        "opening a remote project should show the picker while waiting for Forge"
    );
    let session = [9_u8; 16];
    forge
        .take("POST", "/fs/folders/open")
        .respond(serde_json::json!({
            "Ok": {"session":session, "root":"directory", "home":[{"id":4, "name":"alex", "modified":0}]}
        }));
    forge
        .take("POST", "/fs/folders/list")
        .respond(serde_json::json!({
            "Ok": [{"id":44, "name":"Artisan", "modified":0}]
        }));
    harness.pump_until("the response to arrive", |harness| {
        let sidebar = &harness.app.shell.entry.workspace()?.sidebar;
        let picker = sidebar.picker.as_ref()?;
        (picker.current() == Some("alex")).then_some(())
    });
    harness.aqua.dispatch_window_requests(&mut harness.app);
    harness
        .aqua
        .draw_ready(&mut harness.app, harness.aqua.clock());
    harness.app.ui.ui_mut().build_frame().unwrap();
    assert!(
        crate::shell::wheel::keyed_node(harness.app.ui.ui(), FOLDER_SCROLL).is_some(),
        "Forge responded but the folder list did not replace the loading view"
    );
    drop(harness);
    forge.take("POST", "/fs/folders/close").no_content();
}
