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
