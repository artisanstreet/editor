use super::install;
use super::model::{Choice, Effect, Event, Setup};
use super::view::{self, Props};
use crate::shell::host::{ShellResources, set_window_scale};
use crate::ui::theme::ArtisanTheme;
use aqua::images::ManagedUiApp;
use aqua::mailbox::{Mailbox, Sender};
use aqua::prelude::{
    A11yNode, AccessRevision, AquaWindowId, CursorIcon, DragRegions, FrameReason, InputEvent,
    Instant, NodeId, ObservedWindowState, Scene, WindowEvent,
};
use aqua::{AppCtx, Application, ExternalFrame};
use aqua_protocol::{DialogKind, DialogOutcome, DialogSpec, RequestId};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::rc::Rc;

const MAILBOX: NonZeroUsize =
    NonZeroUsize::new(256).expect("invariant: the setup mailbox capacity 256 is nonzero");

struct SetupApplication {
    ui: ManagedUiApp,
    theme: ArtisanTheme,
    setup: Setup,
    mounted: bool,
    choices: Rc<RefCell<VecDeque<Choice>>>,
    work: Mailbox<Event>,
    folder_request: Option<RequestId>,
    installation: install::Cancel,
}

#[derive(Debug, thiserror::Error)]
pub enum SetupWindowError {
    #[error("start the setup window")]
    Start(#[source] aqua::Error),
    #[error("configure the setup window's layout")]
    Layout,
    #[error("run the setup window: {message}")]
    Run { message: String },
}

pub(super) fn run(setup: Setup) -> Result<(), SetupWindowError> {
    let theme = ArtisanTheme::resolved();
    let window = aqua::window::Window::new()
        .title("Artisan Editor Setup")
        .size(
            aqua::px(crate::measure::narrow(view::WINDOW.0)),
            aqua::px(crate::measure::narrow(view::WINDOW.1)),
        )
        .resizable(false)
        .maximizable(false)
        .appearance(aqua::theme::Theme::appearance(&theme));
    let runtime = aqua::App::new()
        .config(aqua::Config::new("com.artisanstreet.editor").window(window))
        .into_runtime()
        .map_err(SetupWindowError::Start)?;
    let resources = ShellResources::for_runtime(&runtime, 1.0)
        .ok_or(SetupWindowError::Layout)?
        .with_color_profile(aqua_core::ColorProfile::EncodedSrgb);
    runtime
        .run(SetupApplication {
            ui: resources.into_managed(),
            theme,
            setup,
            mounted: false,
            choices: Rc::default(),
            work: Mailbox::new(MAILBOX),
            folder_request: None,
            installation: install::Cancel::default(),
        })
        .map_err(|message| SetupWindowError::Run { message })
}

fn find_distros(sender: Sender<Event>) {
    std::thread::spawn(move || {
        let found = crate::core::runtime::runtime().block_on(crate::core::hosts::wsl_state());
        let event = match found {
            Ok(distros) => {
                Event::DistrosFound(distros.into_iter().map(|distro| distro.name).collect())
            }
            Err(error) => {
                tracing::warn!(
                    error = %::diagnostics::chain(&error),
                    "setup could not list WSL distributions"
                );
                Event::DistrosUnavailable(::diagnostics::chain(&error))
            }
        };
        let _closed = sender.send(event);
    });
}

fn install(arguments: Vec<String>, cancel: install::Cancel, sender: Sender<Event>) {
    std::thread::spawn(move || {
        let progress = sender.clone();
        let result = install::run(&arguments, &cancel, |line| {
            let _closed = progress.send(Event::Progressed(line.to_owned()));
        });
        if let Err(error) = &result {
            tracing::error!(error = %::diagnostics::chain(error), "setup could not install");
        }
        let _closed = sender.send(Event::Finished(result));
    });
}

impl SetupApplication {
    fn perform(&mut self, effect: Effect, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        match effect {
            Effect::PickFolder => {
                self.folder_request = Some(ctx.dialog(
                    id,
                    DialogSpec {
                        kind: DialogKind::PickFolder,
                        title: "Choose where to install Artisan Editor".to_owned(),
                        filters: Vec::new(),
                    },
                ));
            }
            Effect::FindDistros => find_distros(self.work.sender()),
            Effect::Install(arguments) => {
                self.installation = install::Cancel::default();
                install(arguments, self.installation.clone(), self.work.sender());
            }
            Effect::Cancel => self.installation.cancel(),
            Effect::Quit => ctx.quit(),
        }
    }

    fn drain(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        let mut events = self.work.drain();
        events.extend(self.choices.borrow_mut().drain(..).map(Event::Chose));
        let changed = !events.is_empty();
        for event in events {
            if let Some(effect) = self.setup.apply(event) {
                self.perform(effect, ctx, id);
            }
        }
        if changed || !self.mounted {
            self.rebuild(ctx, id);
        }
    }

    fn rebuild(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        let choices = Rc::clone(&self.choices);
        let element = view::screen(
            &self.theme,
            &Props {
                setup: &self.setup,
                reduced_motion: self.ui.ui().host().motion().reduced_motion()
                    == aqua_ui::motion::ReducedMotion::Reduce,
                emit: Rc::new(move |event| choices.borrow_mut().push_back(event)),
            },
        );
        let result = if self.mounted {
            self.ui.ui_mut().refresh(vec![element])
        } else {
            self.ui.ui_mut().mount(|_| element)
        };
        match result {
            Ok(()) => self.mounted = true,
            Err(error) => tracing::error!(%error, "could not show setup"),
        }
        ctx.request_frame(id, FrameReason::DAMAGE);
    }
}

impl Application for SetupApplication {
    fn on_external_file_drag(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        event: &aqua::ExternalFileDrag,
    ) {
        self.ui.on_external_file_drag(ctx, id, event);
    }
    fn input_invalidation_epoch(&self, id: AquaWindowId) -> u64 {
        self.ui.ui().input_invalidation_epoch(id)
    }
    fn color_profile(&self) -> aqua_core::ColorProfile {
        self.ui.color_profile()
    }
    fn color_profile_for(&self, id: AquaWindowId) -> aqua_core::ColorProfile {
        self.ui.color_profile_for(id)
    }
    fn on_click_settings(&mut self, settings: aqua_core::ClickSettings) {
        self.ui.on_click_settings(settings);
    }
    fn on_caption_hover(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        control: Option<aqua_protocol::CaptionControl>,
    ) {
        self.ui.on_caption_hover(ctx, id, control);
    }
    fn on_start(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        self.ui.on_start(ctx, id);
        if let Some(window) = ctx.window_state(id) {
            let ui = self.ui.ui_mut();
            ui.set_viewport(
                crate::measure::narrow(window.inner_size.width),
                crate::measure::narrow(window.inner_size.height),
                crate::measure::narrow(window.scale_factor),
            );
            set_window_scale(ui, crate::measure::narrow(window.scale_factor));
        }
        ctx.bind_mailbox(id, &self.work);
        if let Some(effect) = self.setup.started() {
            self.perform(effect, ctx, id);
        }
        self.drain(ctx, id);
    }
    fn can_close(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) -> bool {
        let closable = self.setup.closable();
        if let Some(effect) = self.setup.apply(Event::CloseRequested) {
            self.perform(effect, ctx, id);
            self.rebuild(ctx, id);
        }
        closable && self.ui.can_close(ctx, id)
    }
    fn on_wake(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId) {
        self.ui.on_wake(ctx, id);
        self.drain(ctx, id);
    }
    fn on_frame_completed(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, sequence: u64) {
        self.ui.on_frame_completed(ctx, id, sequence);
    }
    fn on_animation_frame(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, now: Instant) {
        self.ui.on_animation_frame(ctx, id, now);
    }
    fn on_dialog(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        request: RequestId,
        outcome: DialogOutcome,
    ) {
        if self.folder_request != Some(request) {
            self.ui.on_dialog(ctx, id, request, outcome);
            return;
        }
        self.folder_request = None;
        match crate::ui::dialogs::chosen_path(outcome) {
            Ok(Some(folder)) => self.choices.borrow_mut().push_back(Choice::Located(folder)),
            Ok(None) => {}
            Err(message) => tracing::warn!(%message, "setup could not show the folder picker"),
        }
        self.drain(ctx, id);
    }
    fn on_motion_event(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        event: &aqua_protocol::MotionEvent,
    ) {
        self.ui.on_motion_event(ctx, id, event);
    }
    fn step_input(&mut self, id: AquaWindowId, input: aqua::RuntimeInput) {
        self.ui.step_input(id, input);
    }
    fn take_output(&mut self, id: AquaWindowId) -> aqua::RuntimeOutput {
        self.ui.take_output(id)
    }
    fn motion_commands(&mut self, id: AquaWindowId) -> Vec<aqua_protocol::MotionCommand> {
        self.ui.motion_commands(id)
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(self.ui.ui().cursor())
    }
    fn cursor_for(&self, id: AquaWindowId) -> Option<CursorIcon> {
        self.ui.cursor_for(id)
    }
    fn on_window_event(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, event: &WindowEvent) {
        self.ui.on_window_event(ctx, id, event);
        if let WindowEvent::ScaleChanged(_, scale) = event {
            set_window_scale(self.ui.ui_mut(), crate::measure::narrow(*scale));
            self.rebuild(ctx, id);
        }
    }
    fn on_input(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, event: &InputEvent) {
        self.ui.on_input(ctx, id, event);
        self.drain(ctx, id);
    }
    fn on_a11y_action(
        &mut self,
        ctx: &mut AppCtx<'_>,
        id: AquaWindowId,
        request: &aqua_protocol::A11yActionRequest,
    ) {
        self.ui.on_a11y_action(ctx, id, request);
        self.drain(ctx, id);
    }
    fn prepare_accessibility(
        &mut self,
        window: &ObservedWindowState,
        now: Instant,
    ) -> Option<Instant> {
        self.ui.prepare_accessibility(window, now)
    }
    fn a11y_nodes(&self) -> Option<(NodeId, NodeId, Vec<A11yNode>)> {
        self.ui.a11y_nodes()
    }
    fn a11y_nodes_for(&self, id: AquaWindowId) -> Option<(NodeId, NodeId, Vec<A11yNode>)> {
        self.ui.a11y_nodes_for(id)
    }
    fn a11y_revision_for(&self, id: AquaWindowId) -> Option<AccessRevision> {
        self.ui.ui().a11y_revision_for(id)
    }
    fn chrome_regions(&self, window: &ObservedWindowState) -> Option<DragRegions> {
        self.ui.chrome_regions(window)
    }
    fn externals(&mut self, frame: &mut ExternalFrame<'_>) {
        self.ui.externals(frame);
    }
    fn build_scene(&mut self, window: &ObservedWindowState, now: Instant) -> Option<Instant> {
        self.ui.build_scene(window, now)
    }
    fn scene_mut(&mut self, id: AquaWindowId) -> Option<&mut Scene> {
        self.ui.scene_mut(id)
    }
    fn reactive_runtime(&self) -> Option<&aqua_reactive::Runtime> {
        self.ui.reactive_runtime()
    }
    fn reactive_runtime_for(&self, id: AquaWindowId) -> Option<&aqua_reactive::Runtime> {
        self.ui.reactive_runtime_for(id)
    }
    fn on_render_error(&mut self, ctx: &mut AppCtx<'_>, id: AquaWindowId, message: &str) {
        self.ui.on_render_error(ctx, id, message);
    }
}
