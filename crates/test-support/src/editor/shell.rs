use super::core::{connect, stub_host, test_core_with_clock};
use super::forge::StubForge;
use artisan_api::ThreadId;
use editor_aqua::core::{Clock, Core, EditorFiles, HostConfig, Screen};
use editor_aqua::shell::application::{SectionViews, ShellApplication};
use editor_aqua::shell::host::{Shell, ShellResources};
use editor_aqua::shell::root::RootViews;
use editor_aqua::shell::workspace::Workspace;
use tempfile::TempDir;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Full,
    Reduced,
}

pub struct ThreadShell {
    pub shell: Shell,
    pub resources: ShellResources,
    pub host: HostConfig,
    pub thread: ThreadId,
    pub directory: TempDir,
    pub forge: Option<StubForge>,
}

impl ThreadShell {
    pub fn open(host: &str, thread: &str, motion: Motion) -> Self {
        Self::open_at(host, thread, motion, Clock::system())
    }

    pub fn open_at(host: &str, thread: &str, motion: Motion, clock: Clock) -> Self {
        let forge = editor_aqua::core::runtime::runtime().block_on(StubForge::serve(
            super::forge::empty_state(),
            axum::Router::new(),
        ));
        let config = stub_host(host, "Forge", &forge);
        let mut opened = Self::open_with_clock(config, thread, motion, clock, wait_live);
        opened.forge = Some(forge);
        opened
    }

    pub fn open_on(host: HostConfig, thread: &str, motion: Motion) -> Self {
        Self::open_with_clock(host, thread, motion, Clock::system(), |_, _| {})
    }

    pub fn open_on_at(host: HostConfig, thread: &str, motion: Motion, clock: Clock) -> Self {
        Self::open_with_clock(host, thread, motion, clock, |_, _| {})
    }

    pub fn open_stubbed(forge: &StubForge, host: &str, thread: &str, motion: Motion) -> Self {
        Self::open_stubbed_at(forge, host, thread, motion, Clock::system())
    }

    pub fn open_stubbed_at(
        forge: &StubForge,
        host: &str,
        thread: &str,
        motion: Motion,
        clock: Clock,
    ) -> Self {
        let config = stub_host(host, "Stub", forge);
        Self::open_with_clock(config, thread, motion, clock, wait_live)
    }

    fn open_with_clock(
        host: HostConfig,
        thread: &str,
        motion: Motion,
        clock: Clock,
        prepare: impl FnOnce(&mut Core, &HostConfig),
    ) -> Self {
        let directory = tempfile::tempdir().expect("create a test data folder");
        let files = EditorFiles {
            dir: directory.path().to_owned(),
        };
        let mut resources = ShellResources::new(1.0).expect("create headless shell resources");
        if motion == Motion::Reduced {
            resources
                .ui
                .host_mut()
                .motion_mut()
                .set_reduced_motion(aqua_ui::motion::ReducedMotion::Reduce, 0.0);
        }
        let (mut shell, _) = Shell::new(files, resources.images.clone());
        shell.core = test_core_with_clock(directory.path(), clock);
        shell.core.set_image_assets(resources.images.clone());
        connect(&mut shell.core, &host);
        prepare(&mut shell.core, &host);
        let thread = ThreadId::from(thread);
        shell.core.navigate(Screen::Thread {
            host: host.id.clone(),
            thread: thread.clone(),
        });
        shell.entry.sync(&shell.core);
        let workspace = shell
            .entry
            .workspace_mut()
            .expect("a signed-in shell on a thread shows a workspace");
        workspace
            .conversation_mut()
            .open_thread(&mut shell.core, host.id.clone(), thread.clone());
        workspace.sync_composer(&shell.core, &mut resources.ui);
        Self {
            shell,
            resources,
            host,
            thread,
            directory,
            forge: None,
        }
    }

    pub fn connect_live(&mut self, host: &HostConfig) {
        connect(&mut self.shell.core, host);
        wait_live(&mut self.shell.core, host);
    }

    pub fn workspace(&mut self) -> &mut Workspace {
        self.shell
            .entry
            .workspace_mut()
            .expect("a signed-in shell on a thread shows a workspace")
    }

    pub fn window(&mut self, title: &str) -> aqua::prelude::ObservedWindowState {
        let mut size = aqua::prelude::WindowOptions::default().inner_size;
        size.width = 1000.0;
        size.height = 700.0;
        self.resources.ui.set_viewport(1000.0, 700.0, 1.0);
        aqua::prelude::ObservedWindowState::new(window_id(), title.into(), size)
    }
}

impl std::fmt::Debug for ThreadShell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadShell")
            .field("host", &self.host.id)
            .field("thread", &self.thread)
            .finish_non_exhaustive()
    }
}

fn wait_live(core: &mut Core, host: &HostConfig) {
    crate::wait::wait_until("the stub Forge to go live", crate::wait::LIVENESS, || {
        core.drain_with(|_, _| {});
        core.host(&host.id)
            .is_some_and(editor_aqua::core::HostData::is_live)
    });
}

pub fn window_id() -> aqua::prelude::AquaWindowId {
    aqua::prelude::AquaWindowId::new(1).expect("invariant: window id 1 is non-zero")
}

#[must_use]
pub fn render_region(
    size: aqua_core::Size,
    view: aqua_ui::element::Element,
    key: &str,
) -> image::RgbaImage {
    let runtime = aqua::Aqua::new(aqua::AquaConfig {
        headless: true,
        ..aqua::AquaConfig::default()
    })
    .expect("start a headless Aqua runtime");
    let mut app = ShellResources::for_runtime(&runtime, 1.0)
        .expect("configure the Editor at 100% scaling")
        .ui;
    app.set_viewport(size.w, size.h, 1.0);
    app.mount(|_| view).expect("mount the view");
    app.build_frame().expect("lay out and paint the view");
    let bounds = app
        .tree()
        .visual_rect(super::ui::node_with_key(&app, key))
        .expect("the painted region has bounds");
    crop(&render_frame(&runtime, &app, size), bounds)
}

#[must_use]
pub fn render_frame(
    runtime: &aqua::Aqua,
    app: &aqua::UiApp,
    size: aqua_core::Size,
) -> image::RgbaImage {
    use aqua::render::lower::Lowering;
    use aqua_gpu_ref::{RefBackend, conformance::render};
    use aqua_protocol::GpuBackend;

    let mut gpu = RefBackend::new();
    let frame = Lowering::new(runtime.fonts().clone(), runtime.runs().clone())
        .at(aqua::Instant::ZERO)
        .lower(app.scene(), size, 1.0, gpu.capabilities().plan_limits())
        .expect("lower the painted view");
    gpu.upload(frame.uploads)
        .expect("upload the frame resources");
    let pixels = render(&mut gpu, &frame.plan).expect("render the frame");
    image::RgbaImage::from_raw(pixels.extent.width, pixels.extent.height, pixels.rgba8)
        .expect("the readback fills its extent")
}

#[must_use]
pub fn crop(image: &image::RgbaImage, bounds: aqua_core::Rect) -> image::RgbaImage {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the measured region lies on whole pixels inside the test viewport"
    )]
    let [x, y, w, h] = [bounds.x, bounds.y, bounds.w, bounds.h].map(|v| v.round() as u32);
    image::imageops::crop_imm(image, x, y, w, h).to_image()
}

pub fn signed_in_app<V: SectionViews>(
    directory: &std::path::Path,
    views: V,
) -> ShellApplication<V> {
    let files = EditorFiles {
        dir: directory.to_owned(),
    };
    let resources = ShellResources::new(1.0).expect("create shell resources");
    let mut app = ShellApplication::new(files, resources, views);
    let mut core = super::core::test_core(directory);
    core.set_image_assets(app.shell.images().clone());
    app.shell.core = core;
    app.shell.entry.sync(&app.shell.core);
    app
}

pub fn mount_open(
    directory: &TempDir,
    resources: ShellResources,
    shell: Shell,
    window: &aqua::prelude::ObservedWindowState,
) -> ShellApplication<RootViews> {
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: directory.path().join("editor"),
        },
        resources,
        RootViews::default(),
    );
    app.shell = shell;
    let ui = app.ui.ui_mut();
    let element = app
        .views
        .build(&mut app.shell, ui, window)
        .expect("build the open thread");
    ui.mount(|_| element).expect("mount the open thread");
    ui.build_frame().expect("draw the first frame");
    app.mounted = true;
    app
}

pub fn headless(window: aqua::prelude::ObservedWindowState) -> aqua::Aqua {
    let mut runtime = aqua::Aqua::new(aqua::AquaConfig {
        headless: true,
        ..aqua::AquaConfig::default()
    })
    .expect("start a headless Aqua runtime");
    runtime.add_headless_window(window);
    runtime
}

pub struct RootFrames<'a> {
    pub root: &'a mut RootViews,
    pub shell: &'a mut Shell,
    pub ui: &'a mut aqua::UiApp,
}

impl std::fmt::Debug for RootFrames<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RootFrames").finish_non_exhaustive()
    }
}

impl aqua::Application for RootFrames<'_> {
    fn on_window_event(
        &mut self,
        _: &mut aqua::AppCtx<'_>,
        _: aqua::prelude::AquaWindowId,
        _: &aqua::prelude::WindowEvent,
    ) {
    }

    fn on_input(
        &mut self,
        _: &mut aqua::AppCtx<'_>,
        _: aqua::prelude::AquaWindowId,
        _: &aqua::prelude::InputEvent,
    ) {
    }

    fn build_scene(
        &mut self,
        _: &aqua::prelude::ObservedWindowState,
        _: aqua::Instant,
    ) -> Option<aqua::Instant> {
        None
    }

    fn on_frame_completed(
        &mut self,
        ctx: &mut aqua::AppCtx<'_>,
        id: aqua::prelude::AquaWindowId,
        sequence: u64,
    ) {
        self.root
            .frame_completed(self.shell, self.ui, ctx, id, sequence);
    }
}

pub fn wait_for_draft(
    session: &editor_aqua::composer::persistence::DraftHandle,
    until: impl Fn(&editor_aqua::composer::draft_session::DraftSession) -> bool,
) {
    let mut changed = session.subscribe();
    editor_aqua::core::runtime::runtime().block_on(async {
        tokio::time::timeout(crate::wait::LIVENESS, async {
            while !session.read(&until) {
                changed
                    .changed()
                    .await
                    .expect("draft updates stay open while the session is held");
            }
        })
        .await
        .expect("the draft reaches the expected state");
    });
}

pub fn recovered(session: &editor_aqua::composer::persistence::DraftHandle) {
    wait_for_draft(session, |state| !state.recovering());
}
