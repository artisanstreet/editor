use super::{
    desktop::Follower,
    displays::{self, Screen},
    duplication::{Duplication, DuplicationError, Seen},
    screenshot,
    worker::{Resident, Worker},
};
use crate::{
    frame::Surface,
    shared::platform::{Capture, Image},
};
use artisan_api::desktop::shared::{CaptureFailure, DisplayId};
use diagnostics::RecurringError;
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

const LIST_AGAIN: Duration = Duration::from_millis(500);
const TRY_AGAIN: Duration = Duration::from_secs(1);

enum Method {
    Untried,
    Duplicating(Box<Duplication>),
    Copying { since: Instant },
}

struct View {
    method: Method,
    duplication_errors: RecurringError,
    copy_errors: RecurringError,
    last: Option<Arc<Surface>>,
}

impl View {
    const fn new() -> Self {
        Self {
            method: Method::Untried,
            duplication_errors: RecurringError::new(),
            copy_errors: RecurringError::new(),
            last: None,
        }
    }

    fn keep(&mut self, surface: Surface) -> Arc<Surface> {
        if let Some(last) = &self.last
            && last.size() == surface.size()
            && last.bytes() == surface.bytes()
        {
            return Arc::clone(last);
        }
        let surface = Arc::new(surface);
        self.last = Some(Arc::clone(&surface));
        surface
    }

    fn copy(&mut self, screen: &Screen) -> Result<Arc<Surface>, CaptureFailure> {
        match screenshot::take(screen) {
            Ok(surface) => {
                self.copy_errors.clear();
                Ok(self.keep(surface))
            }
            Err(error) => {
                if tracing::enabled!(tracing::Level::WARN)
                    && let Some((error, skipped)) = self.copy_errors.report(Instant::now(), &error)
                {
                    tracing::warn!(display = %screen.display.id, %error, skipped, "copy the screen");
                }
                Err(CaptureFailure::Failed)
            }
        }
    }

    fn fall_back(
        &mut self,
        screen: &Screen,
        error: &DuplicationError,
    ) -> Result<Arc<Surface>, CaptureFailure> {
        let since = Instant::now();
        if tracing::enabled!(tracing::Level::INFO)
            && let Some((error, skipped)) = self.duplication_errors.report(since, error)
        {
            tracing::info!(display = %screen.display.id, %error, skipped, "copy the screen without duplication");
        }
        self.method = Method::Copying { since };
        self.copy(screen)
    }

    fn duplicate(&mut self, screen: &Screen) -> Result<Arc<Surface>, CaptureFailure> {
        let mut duplication = match Duplication::open(screen) {
            Ok(duplication) => duplication,
            Err(error) => return self.fall_back(screen, &error),
        };
        let first = match duplication.first() {
            Ok(first) => first,
            Err(error) => return self.fall_back(screen, &error),
        };
        self.duplication_errors.clear();
        self.method = Method::Duplicating(Box::new(duplication));
        match first {
            Seen::New(surface) => {
                self.copy_errors.clear();
                Ok(self.keep(surface))
            }
            Seen::Same => self.copy(screen),
        }
    }

    fn grab(&mut self, screen: &Screen) -> Result<Arc<Surface>, CaptureFailure> {
        match &mut self.method {
            Method::Copying { since } if since.elapsed() < TRY_AGAIN => self.copy(screen),
            Method::Untried | Method::Copying { .. } => self.duplicate(screen),
            Method::Duplicating(duplication) => match duplication.next() {
                Ok(Seen::New(surface)) => {
                    self.copy_errors.clear();
                    let surface = Arc::new(surface);
                    self.last = Some(Arc::clone(&surface));
                    Ok(surface)
                }
                Ok(Seen::Same) => match &self.last {
                    Some(last) => Ok(Arc::clone(last)),
                    None => self.copy(screen),
                },
                Err(error) => {
                    tracing::debug!(display = %screen.display.id, error = %diagnostics::chain(&error), "duplicate the screen again");
                    self.method = Method::Untried;
                    self.duplicate(screen)
                }
            },
        }
    }
}

#[derive(Default)]
struct Studio {
    follower: Follower,
    screens: Vec<Screen>,
    listed: Option<Instant>,
    views: BTreeMap<DisplayId, View>,
}

impl Resident for Studio {}

impl Studio {
    fn refresh(&mut self) -> Result<(), CaptureFailure> {
        self.screens = displays::read().map_err(|error| {
            tracing::warn!(error = %diagnostics::chain(&error), "find the displays to capture");
            CaptureFailure::Failed
        })?;
        self.listed = Some(Instant::now());
        self.views
            .retain(|id, _| self.screens.iter().any(|screen| screen.display.id == *id));
        Ok(())
    }

    fn grab(&mut self, display: DisplayId) -> Result<Image, CaptureFailure> {
        let moved = self.follower.follow().map_err(|error| error.capture())?;
        if moved {
            self.views.clear();
        }
        if moved
            || self
                .listed
                .is_none_or(|listed| listed.elapsed() > LIST_AGAIN)
        {
            self.refresh()?;
        }
        let screen = self
            .screens
            .iter()
            .find(|screen| screen.display.id == display)
            .ok_or(CaptureFailure::DisplayGone { display })?;
        self.views
            .entry(display)
            .or_insert_with(View::new)
            .grab(screen)
            .map(Image)
    }
}

#[derive(Debug)]
pub struct ScreenCapture(Worker<Studio>);

impl ScreenCapture {
    pub(super) fn open() -> Result<Self, std::io::Error> {
        Worker::start("desktop-capture", Studio::default).map(Self)
    }
}

impl Capture for ScreenCapture {
    async fn grab(&mut self, display: DisplayId) -> Result<Image, CaptureFailure> {
        self.0.ask(move |studio| studio.grab(display)).await
    }
}
