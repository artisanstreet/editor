use super::{
    record::{CaptureRecord, Context as RecordContext},
    scenario::{NoThread, Route, Scenario, ScenarioError},
    script::{Button, Keystroke, ScriptError, Step, parse, types_text},
    surface::{SaveError, Surface, SurfaceError},
};
use crate::shell::{application::ShellApplication, host::ShellResources, root::RootViews};
use aqua::prelude::{AquaWindowId, ObservedWindowState};
use aqua::{Application, Aqua, AquaConfig};
use aqua_core::{
    ColorProfile, InputEvent, Key, KeyEvent, Modifiers, Point, PointerButton, PointerEvent,
    PointerKind, ScrollDelta,
};
use aqua_protocol::{LogicalSize, WindowEvent};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const STABLE_FRAMES: usize = 5;
const STABLE_FOR: Duration = Duration::from_millis(400);
const PUMP_INTERVAL: Duration = Duration::from_millis(8);
const FILM_FRAME: Duration = Duration::from_nanos(16_666_667);

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(
        "invalid capture size {width}x{height}, both dimensions must be finite and at least 320"
    )]
    Viewport { width: f64, height: f64 },
    #[error("capture scale {scale} is not positive")]
    Scale { scale: f64 },
    #[error("start the window system: {message}")]
    Start { message: String },
    #[error("set up the capture scenario")]
    Scenario(#[source] ScenarioError),
    #[error("choose the screen to capture")]
    Screen(#[source] NoThread),
    #[error("configure the Editor layout at scale {scale}")]
    Layout { scale: f64 },
    #[error("stop one computer")]
    StopMachine(#[source] super::scenario::UnknownMachine),
    #[error("render the window")]
    Surface(#[source] SurfaceError),
    #[error("the expected label {label:?} is outside the captured viewport or missing")]
    MissingLabel { label: String },
    #[error("the window did not settle within {timeout:?}")]
    Unsettled { timeout: Duration },
    #[error("the capture path {} has no file name", path.display())]
    NoFileName { path: PathBuf },
    #[error("save the capture")]
    Save(#[source] SaveError),
    #[error("encode the capture record {name}")]
    EncodeRecord {
        name: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("write the capture record {}", path.display())]
    WriteRecord {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("script step {step} failed")]
    Step {
        step: usize,
        #[source]
        source: Box<Self>,
    },
    #[error("repeat captures differ: {}", names.join(", "))]
    Unstable { names: Vec<String> },
    #[error("parse the capture script")]
    Script(#[source] ScriptError),
    #[error("a film is already rolling into {}", path.display())]
    FilmRolling { path: PathBuf },
    #[error("no film is rolling; start one with `film <dir>`")]
    NoFilm,
    #[error("create the film directory {}", path.display())]
    FilmDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("encode the cursor track of {}", path.display())]
    EncodeCursor {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("write the cursor track {}", path.display())]
    WriteCursor {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug)]
struct Film {
    dir: PathBuf,
    now: aqua_protocol::Instant,
    cursor: Vec<CursorFrame>,
    pressed: bool,
}

#[derive(Debug, serde::Serialize)]
struct CursorFrame {
    x: f32,
    y: f32,
    pressed: bool,
    icon: String,
}

fn ease(progress: f32) -> f32 {
    if progress < 0.5 {
        4.0 * progress * progress * progress
    } else {
        1.0 - (-2.0f32).mul_add(progress, 2.0).powi(3) / 2.0
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub(crate) fixture: PathBuf,
    pub(crate) route: Route,
    pub(crate) route_name: String,
    pub(crate) logical: (f64, f64),
    pub(crate) scale: f64,
    pub(crate) focused: bool,
    pub(crate) out_dir: PathBuf,
    pub(crate) latency: Option<Duration>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .field("surface", &self.surface)
            .finish_non_exhaustive()
    }
}

pub struct Session {
    aqua: Aqua,
    app: ShellApplication<RootViews>,
    id: AquaWindowId,
    observed: ObservedWindowState,
    surface: Surface,
    tap: std::rc::Rc<std::cell::RefCell<Vec<aqua_protocol::RenderCommand>>>,
    render: aqua_runtime::RenderSide,
    scenario: Scenario,
    options: Options,
    pointer: Point,
    sequence: u64,
    records: Vec<CaptureRecord>,
    film: Option<Film>,
}

fn pointer(at: Point, buttons: u8) -> PointerEvent {
    PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: at,
        buttons,
    }
}

impl Session {
    fn start(options: Options) -> Result<Self, SessionError> {
        if [options.logical.0, options.logical.1]
            .into_iter()
            .any(|value| !value.is_finite() || value < 320.0)
        {
            return Err(SessionError::Viewport {
                width: options.logical.0,
                height: options.logical.1,
            });
        }
        if !(options.scale.is_finite() && options.scale > 0.0) {
            return Err(SessionError::Scale {
                scale: options.scale,
            });
        }
        let mut config = AquaConfig {
            headless: true,
            ..AquaConfig::default()
        };
        "Artisan Editor".clone_into(&mut config.window.title);
        let mut aqua = Aqua::new(config).map_err(|message| SessionError::Start { message })?;
        let (scenario, mut core) =
            Scenario::start(&options.fixture, options.latency, &options.route)
                .map_err(SessionError::Scenario)?;
        core.navigate(
            scenario
                .screen(&options.route)
                .map_err(SessionError::Screen)?,
        );
        let resources = ShellResources::for_runtime(&aqua, crate::measure::narrow(options.scale))
            .ok_or(SessionError::Layout {
                scale: options.scale,
            })?
            .with_color_profile(ColorProfile::EncodedSrgb);
        let surface = Surface::new(
            options.logical.0,
            options.logical.1,
            options.scale,
            aqua.fonts().clone(),
            aqua.runs().clone(),
        )
        .map_err(SessionError::Surface)?;
        let mut app = ShellApplication::for_qualification(core, resources, RootViews::default());
        if options.route == Route::Local(super::scenario::LocalScreen::Welcome) {
            app.shell.entry.setup.start_here();
        } else if let Route::Setup(page) = &options.route {
            app.shell.entry.setup.preview(*page);
            app.shell.entry.controller.check_computer(&app.shell.core);
        }
        let tap = app.tap_render();
        let id = AquaWindowId::new(1).expect("invariant: window id 1 is nonzero");
        let mut size = aqua::prelude::WindowOptions::default().inner_size;
        size.width = options.logical.0;
        size.height = options.logical.1;
        let mut observed = ObservedWindowState::new(id, "Artisan Editor".to_owned(), size);
        observed.scale_factor = options.scale;
        observed.focused = options.focused;
        aqua.add_headless_window(observed.clone());
        aqua.dispatch_start(&mut app, id);
        aqua.dispatch_window_event(&mut app, id, &WindowEvent::ScaleChanged(id, options.scale));
        aqua.dispatch_window_event(
            &mut app,
            id,
            &WindowEvent::Resized(id, LogicalSize::new(options.logical.0, options.logical.1)),
        );
        if options.focused {
            aqua.dispatch_input(&mut app, id, &InputEvent::Focused(true));
        }
        Ok(Self {
            aqua,
            app,
            id,
            observed,
            surface,
            tap,
            render: aqua_runtime::RenderSide::new(),
            scenario,
            options,
            pointer: Point::new(0.0, 0.0),
            sequence: 0,
            records: Vec::new(),
            film: None,
        })
    }

    fn apply_stage(&mut self) {
        let stage = &self.scenario.fixture.stage;
        let hosts: Vec<_> = self
            .app
            .shell
            .core
            .hosts()
            .map(|(config, _)| config.id.clone())
            .collect();
        for id in hosts {
            let Some(host) = self.app.shell.core.host_mut(&id) else {
                continue;
            };
            if let Some(desktop) = stage
                .machines
                .iter()
                .find(|machine| machine.host() == id)
                .and_then(|machine| machine.desktop)
                && host.desktop != desktop
            {
                host.desktop = desktop;
                self.app
                    .views
                    .note_staged(crate::core::HostChange::Metadata);
            }
            for status in &stage.engines {
                if host.engines.get(&status.engine) != Some(status) {
                    host.engines.insert(status.engine, status.clone());
                    self.app.views.note_staged(crate::core::HostChange::Engines);
                }
            }
        }
    }

    fn frame(&mut self) -> Result<(), SessionError> {
        self.apply_stage();
        self.aqua.dispatch_wake(&mut self.app, self.id);
        self.aqua.dispatch_window_requests(&mut self.app);
        if let Some(window) = self.aqua.observed(self.id) {
            self.observed = window.clone();
            self.surface.scale = crate::measure::narrow(window.scale_factor);
        }
        let now = self
            .film
            .as_ref()
            .map_or_else(|| self.aqua.clock(), |film| film.now);
        self.aqua.draw_ready(&mut self.app, now);
        self.surface
            .register_externals(&mut self.app, &self.observed, now);
        self.app.build_scene(&self.observed, now);
        self.aqua.flush_output(&mut self.app, self.id);
        let commands = std::mem::take(&mut *self.tap.borrow_mut());
        self.render.step(aqua_protocol::RenderInput {
            commands,
            feedback: Vec::new(),
            present_at: now,
        });
        if let Some(transition) = self.app.captured_transition.take() {
            self.surface.begin_transition(transition);
        }
        self.surface
            .draw(self.render.scene(), now)
            .map_err(SessionError::Surface)?;
        self.sequence += 1;
        self.aqua
            .dispatch_frame_completed(&mut self.app, self.id, self.sequence);
        Ok(())
    }

    fn dispatch(&mut self, events: &[InputEvent]) -> Result<(), SessionError> {
        for event in events {
            self.aqua.dispatch_input(&mut self.app, self.id, event);
        }
        self.frame()
    }

    fn settle(&mut self, timeout: Duration) -> Result<(), SessionError> {
        let deadline = Instant::now() + timeout;
        let mut previous: Option<Vec<u8>> = None;
        let mut identical = 0;
        let mut stable_since = Instant::now();
        loop {
            self.frame()?;
            let ready = self.app.shell.core.entry_gate() == &crate::core::EntryGate::SignedOut
                || self
                    .app
                    .shell
                    .core
                    .host(&self.scenario.host)
                    .is_some_and(|host| host.is_live() && !host.has_requests_in_flight())
                    && self.app.shell.core.pending_work() == 0;
            let pixels = self.surface.read().map_err(SessionError::Surface)?.rgba;
            if ready && previous.as_ref() == Some(&pixels) {
                identical += 1;
            } else {
                identical = 0;
                stable_since = Instant::now();
            }
            previous = Some(pixels);
            if identical >= STABLE_FRAMES && stable_since.elapsed() >= STABLE_FOR {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(SessionError::Unsettled { timeout });
            }
            std::thread::sleep(PUMP_INTERVAL);
        }
    }

    fn wait(&mut self, duration: Duration) -> Result<(), SessionError> {
        let until = Instant::now() + duration;
        while Instant::now() < until {
            self.frame()?;
            std::thread::sleep(PUMP_INTERVAL.min(until.saturating_duration_since(Instant::now())));
        }
        self.frame()
    }

    fn click(&mut self, at: Point, button: Button) -> Result<(), SessionError> {
        let (core_button, mask) = match button {
            Button::Left => (PointerButton::Primary, 1),
            Button::Right => (PointerButton::Secondary, 2),
        };
        self.pointer = at;
        self.dispatch(&[
            InputEvent::PointerMove(pointer(at, 0)),
            InputEvent::PointerDown(pointer(at, mask), core_button),
            InputEvent::PointerUp(pointer(at, 0), core_button),
        ])
    }

    fn key(&mut self, keystroke: &Keystroke) -> Result<(), SessionError> {
        let event = KeyEvent {
            key: keystroke.key,
            modifiers: keystroke.modifiers,
            repeat: false,
        };
        let mut events = vec![InputEvent::KeyDown(event)];
        if let Some(character) = types_text(keystroke) {
            events.push(InputEvent::TextInput {
                text: character.to_string(),
            });
        }
        events.push(InputEvent::KeyUp(event));
        self.dispatch(&events)
    }

    fn type_text(&mut self, text: &str) -> Result<(), SessionError> {
        for character in text.chars() {
            self.key(&Keystroke {
                key: Key::Char(character),
                modifiers: Modifiers::NONE,
            })?;
        }
        Ok(())
    }

    fn roll(&mut self, dir: &Path) -> Result<(), SessionError> {
        if let Some(film) = &self.film {
            return Err(SessionError::FilmRolling {
                path: film.dir.clone(),
            });
        }
        let dir = if dir.is_absolute() {
            dir.to_path_buf()
        } else {
            self.options.out_dir.join(dir)
        };
        std::fs::create_dir_all(&dir).map_err(|source| SessionError::FilmDirectory {
            path: dir.clone(),
            source,
        })?;
        self.film = Some(Film {
            dir,
            now: self.aqua.clock(),
            cursor: Vec::new(),
            pressed: false,
        });
        Ok(())
    }

    fn film_frame(&mut self) -> Result<(), SessionError> {
        self.frame()?;
        let pixels = self.surface.read().map_err(SessionError::Surface)?;
        let at = self.pointer;
        let icon = format!("{:?}", self.app.cursor_for(self.id).unwrap_or_default());
        let film = self.film.as_mut().ok_or(SessionError::NoFilm)?;
        pixels
            .save(&film.dir.join(format!("{:05}.png", film.cursor.len())))
            .map_err(SessionError::Save)?;
        film.cursor.push(CursorFrame {
            x: at.x,
            y: at.y,
            pressed: std::mem::take(&mut film.pressed),
            icon,
        });
        film.now += FILM_FRAME;
        Ok(())
    }

    fn glide(&mut self, to: Point, frames: u32) -> Result<(), SessionError> {
        if self.film.is_none() {
            return Err(SessionError::NoFilm);
        }
        let from = self.pointer;
        for frame in 1..=frames {
            let progress = ease(crate::measure::narrow(f64::from(frame) / f64::from(frames)));
            let at = Point::new(
                (to.x - from.x).mul_add(progress, from.x),
                (to.y - from.y).mul_add(progress, from.y),
            );
            self.pointer = at;
            self.dispatch(&[InputEvent::PointerMove(pointer(at, 0))])?;
            self.film_frame()?;
        }
        Ok(())
    }

    fn cut(&mut self) -> Result<(), SessionError> {
        let film = self.film.take().ok_or(SessionError::NoFilm)?;
        let path = film.dir.join("cursor.json");
        let bytes =
            serde_json::to_vec(&film.cursor).map_err(|source| SessionError::EncodeCursor {
                path: path.clone(),
                source,
            })?;
        std::fs::write(&path, bytes).map_err(|source| SessionError::WriteCursor {
            path: path.clone(),
            source,
        })?;
        tracing::info!(path = %film.dir.display(), frames = film.cursor.len(), "cut the film");
        Ok(())
    }

    fn capture(&mut self, path: &Path) -> Result<(), SessionError> {
        self.frame()?;
        let first = self.surface.read().map_err(SessionError::Surface)?;
        self.frame()?;
        let second = self.surface.read().map_err(SessionError::Surface)?;
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| SessionError::NoFileName {
                path: path.to_owned(),
            })?
            .to_owned();
        let record = CaptureRecord::describe(
            &RecordContext {
                name: &name,
                route: &self.options.route_name,
                logical: self.options.logical,
                surface: &self.surface,
                repeat_identical: first.rgba == second.rgba,
            },
            &first,
        );
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.options.out_dir.join(path)
        };
        first.save(&path).map_err(SessionError::Save)?;
        let bytes =
            serde_json::to_vec_pretty(&record).map_err(|source| SessionError::EncodeRecord {
                name: name.clone(),
                source,
            })?;
        let record_path = path.with_extension("json");
        std::fs::write(&record_path, bytes).map_err(|source| SessionError::WriteRecord {
            path: record_path,
            source,
        })?;
        tracing::info!(path = %path.display(), identical = record.repeat_identical, "captured the window");
        self.records.push(record);
        Ok(())
    }

    fn perform(&mut self, step: &Step) -> Result<bool, SessionError> {
        match step {
            Step::Wait(duration) => self.wait(*duration)?,
            Step::Move(at) => {
                self.pointer = *at;
                self.dispatch(&[InputEvent::PointerMove(pointer(*at, 0))])?;
            }
            Step::Click(at, button) => {
                self.click(*at, *button)?;
                if let Some(film) = self.film.as_mut() {
                    film.pressed = true;
                }
            }
            Step::Scroll(at, pixels) => {
                self.pointer = *at;
                let clock = self.aqua.clock();
                if let Some(film) = self.film.as_mut() {
                    film.now = film.now.max(clock);
                }
                self.dispatch(&[
                    InputEvent::PointerMove(pointer(*at, 0)),
                    InputEvent::Scroll {
                        source: aqua_core::ScrollSource::Wheel,
                        phase: aqua_core::ScrollPhase::NotReported,
                        at: *at,
                        delta: ScrollDelta::Pixels {
                            x: 0.0,
                            y: -*pixels,
                        },
                    },
                ])?;
            }
            Step::Type(text) => self.type_text(text)?,
            Step::Key(keystroke) => self.key(keystroke)?,
            Step::Settle(timeout) => self.settle(*timeout)?,
            Step::ExpectVisible(label) => {
                let (width, height) = self.options.logical;
                let visible = self
                    .app
                    .ui
                    .ui()
                    .tree()
                    .emit_semantics()
                    .into_iter()
                    .any(|node| {
                        node.label == *label
                            && node.bounds.is_some_and(|rect| {
                                !rect.is_empty()
                                    && rect.x >= 0.0
                                    && rect.y >= 0.0
                                    && f64::from(rect.x + rect.w) <= width
                                    && f64::from(rect.y + rect.h) <= height
                            })
                    });
                if !visible {
                    return Err(SessionError::MissingLabel {
                        label: label.clone(),
                    });
                }
            }
            Step::Capture(path) => self.capture(path)?,
            Step::Film(dir) => self.roll(dir)?,
            Step::Hold(frames) => {
                for _ in 0..*frames {
                    self.film_frame()?;
                }
            }
            Step::Glide(to, frames) => self.glide(*to, *frames)?,
            Step::Cut => self.cut()?,
            Step::StopForge(None) => self.scenario.shutdown(),
            Step::StopForge(Some(machine)) => self
                .scenario
                .stop_machine(machine)
                .map_err(SessionError::StopMachine)?,
            Step::Quit => return Ok(false),
        }
        Ok(true)
    }

    fn run(&mut self, steps: &[Step]) -> Result<(), SessionError> {
        for (index, step) in steps.iter().enumerate() {
            tracing::info!(step = index + 1, "script step");
            if !self.perform(step).map_err(|source| SessionError::Step {
                step: index + 1,
                source: Box::new(source),
            })? {
                break;
            }
        }
        let names: Vec<_> = self
            .records
            .iter()
            .filter(|record| !record.repeat_identical)
            .map(|record| record.name.clone())
            .collect();
        if !names.is_empty() {
            return Err(SessionError::Unstable { names });
        }
        Ok(())
    }

    fn finish(mut self) -> Vec<CaptureRecord> {
        self.scenario.shutdown();
        self.records
    }
}

pub(crate) fn run_script(
    options: Options,
    script: &str,
) -> Result<Vec<CaptureRecord>, SessionError> {
    let steps = parse(script).map_err(SessionError::Script)?;
    let mut session = Session::start(options)?;
    let result = session.run(&steps);
    let records = session.finish();
    result.map(|()| records)
}

#[cfg(test)]
#[path = "../../tests/capture/session.rs"]
mod tests;
