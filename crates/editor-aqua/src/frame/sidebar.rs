use crate::frame::scramble::Rows;
use crate::frame::view::{INK_X, WORDMARK_INK_LEFT, WORDMARK_WIDTH};
use crate::frame::wordmark::Wordmark;
use crate::shell::duo::Duo;
use crate::ui::chrome::glide::{CubicBezier, Glide, Transition};
use crate::ui::chrome::menu::{self, Effect, Menu};
use crate::ui::form::Form;
use artisan_api::{ProjectId, ThreadId};
use std::collections::VecDeque;
use std::{cell::RefCell, rc::Rc, time::Duration};
use web_time::Instant;

pub const OPEN_WIDTH: f32 = 336.0;
const COLLAPSE_BELOW: f32 = 960.0;
const RESTORE_AT: f32 = 992.0;
const THREAD_MIN_WIDTH: f32 = 600.0;
const DRAWER_REVEAL: f32 = 48.0;
pub const COLLAPSED_WIDTH: f32 =
    2.0f32.mul_add(-WORDMARK_INK_LEFT, 2.0f32.mul_add(INK_X, WORDMARK_WIDTH));
pub const RESIZE: Transition = Transition {
    duration: Duration::from_millis(300),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};
const REFRESH: Duration = Duration::from_secs(1);
const SEARCH_OPEN: Transition = Transition {
    duration: Duration::from_millis(250),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};
const SEARCH_CLOSE: Transition = Transition {
    duration: Duration::from_millis(150),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Event {
    Hover(bool),
    Toggle,
    Drawer(bool),
    Search(bool),
    Account(menu::Event),
    Navigate(Command),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    Open(ThreadId),
    OpenUrl(String),
    Project(ProjectId),
    Agent(Option<artisan_api::ItemId>),
    Outline,
    Settle {
        host: crate::core::HostId,
        instance: crate::core::HostInstance,
        thread: ThreadId,
        observed_seq: artisan_api::Seq,
    },
    New,
    Marketplace,
    Computers,
    Usage,
    Settings,
    Threads,
}

#[derive(Debug)]
pub struct Sidebar {
    open: bool,
    forced: bool,
    form: Form,
    duo: Option<Duo>,
    drawer: Glide,
    drawer_width: f32,
    width_limit: f32,
    width: Glide,
    wordmark: Wordmark,
    menu: Menu,
    effects: Vec<Effect>,
    commands: Vec<Command>,
    refreshed: Option<Instant>,
    search: Glide,
    search_motion: Transition,
    focus_search: bool,
    events: Rc<RefCell<VecDeque<Event>>>,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            open: true,
            forced: false,
            form: Form::Desktop,
            duo: None,
            drawer: Glide::Resting(0.0),
            drawer_width: OPEN_WIDTH,
            width_limit: OPEN_WIDTH,
            width: Glide::Resting(OPEN_WIDTH),
            wordmark: Wordmark::default(),
            menu: Menu::default(),
            effects: Vec::new(),
            commands: Vec::new(),
            refreshed: None,
            search: Glide::Resting(0.0),
            search_motion: SEARCH_OPEN,
            focus_search: false,
            events: Rc::default(),
        }
    }
}

impl Sidebar {
    #[must_use]
    pub fn emit(&self) -> Rc<dyn Fn(Event)> {
        let events = Rc::clone(&self.events);
        Rc::new(move |event| events.borrow_mut().push_back(event))
    }

    #[must_use]
    pub fn open(&self) -> bool {
        self.form.phone() || (self.open && !self.forced)
    }

    #[must_use]
    pub const fn form(&self) -> Form {
        self.form
    }

    #[must_use]
    pub const fn duo(&self) -> Option<Duo> {
        self.duo
    }

    #[must_use]
    pub fn list_page(&self) -> crate::frame::control_bar::ListPage {
        use crate::frame::control_bar::ListPage;
        if !self.form.phone() {
            ListPage::Docked
        } else if self.drawer.target() > 0.5 {
            ListPage::Shown
        } else {
            ListPage::Hidden
        }
    }

    #[must_use]
    pub fn has_control_bar(&self) -> bool {
        self.duo.is_some_and(|duo| duo.bar().is_some())
    }

    #[must_use]
    pub fn width(&self, now: Instant) -> f32 {
        if self.form.phone() {
            self.drawer_width
        } else {
            self.width.value(now, RESIZE).min(self.width_limit)
        }
    }

    #[must_use]
    pub fn blend(&self, now: Instant) -> f32 {
        if self.form.phone() || self.duo.is_some() {
            return 1.0;
        }
        let progress = (self.width(now) - COLLAPSED_WIDTH) / (OPEN_WIDTH - COLLAPSED_WIDTH);
        progress.mul_add(2.0, -1.0).clamp(-1.0, 1.0)
    }

    #[must_use]
    pub fn sheet_width(&self, window_width: f32, now: Instant) -> f32 {
        let beside = if self.form.phone() {
            2.0 * crate::frame::view::PHONE_PADDING
        } else {
            self.width(now) + crate::frame::view::SHEET_PADDING
        };
        (window_width - beside).max(0.0)
    }

    #[must_use]
    pub fn resting_sheet_width(&self, window_width: f32) -> f32 {
        let beside = if self.form.phone() {
            2.0 * crate::frame::view::PHONE_PADDING
        } else {
            self.width.target().min(self.width_limit) + crate::frame::view::SHEET_PADDING
        };
        (window_width - beside).max(0.0)
    }

    #[must_use]
    pub fn drawer(&self, now: Instant) -> Option<f32> {
        self.form.phone().then(|| self.drawer.value(now, RESIZE))
    }

    pub(crate) fn show_list(&mut self, now: Instant, reduced: bool) {
        if self.form.phone() {
            self.show_drawer(true, now, reduced);
        }
    }

    fn show_drawer(&mut self, shown: bool, now: Instant, reduced: bool) {
        let target = f32::from(u8::from(shown));
        if self.drawer.target().total_cmp(&target).is_ne() {
            self.drawer = self.drawer.retarget(target, now, RESIZE, reduced);
        }
    }

    pub fn fit(
        &mut self,
        window: crate::shell::layout::Size,
        duo: Option<Duo>,
        now: Instant,
        reduced: bool,
    ) {
        let window_width = window.width;
        self.duo = duo;
        if let Some(list) = duo.and_then(Duo::list_width) {
            self.dock(list);
            return;
        }
        (self.form, self.drawer_width) = match duo {
            Some(duo) => (duo.page_form(window, window_width), window_width),
            None => (
                window.form(),
                (window_width - DRAWER_REVEAL).clamp(0.0, OPEN_WIDTH),
            ),
        };
        if self.form.phone() {
            self.search = Glide::Resting(0.0);
            return;
        }
        self.drawer = Glide::Resting(0.0);
        let visible_width = self.width(now);
        let threshold = if self.forced {
            RESTORE_AT
        } else {
            COLLAPSE_BELOW
        };
        self.forced = window_width < threshold;
        if self.open() {
            self.search = Glide::Resting(0.0);
        }
        self.width_limit = (window_width - THREAD_MIN_WIDTH - crate::frame::view::SHEET_PADDING)
            .clamp(COLLAPSED_WIDTH, OPEN_WIDTH);
        let target = if self.open() {
            OPEN_WIDTH
        } else {
            COLLAPSED_WIDTH
        };
        if self.width.target().total_cmp(&target).is_ne() || (reduced && self.width.running()) {
            if self.width.value(now, RESIZE) > visible_width {
                self.width = Glide::Resting(visible_width);
            }
            self.width = self.width.retarget(target, now, RESIZE, reduced);
        }
    }

    fn dock(&mut self, list: f32) {
        self.form = Form::Desktop;
        self.forced = false;
        self.open = true;
        self.drawer = Glide::Resting(0.0);
        self.search = Glide::Resting(0.0);
        self.width_limit = list;
        self.width = Glide::Resting(list);
    }

    #[must_use]
    pub(crate) fn search(&self, now: Instant) -> f32 {
        self.search.value(now, self.search_motion)
    }

    #[must_use]
    pub(crate) fn searching(&self) -> bool {
        self.search.target() > 0.5 || self.search.running()
    }

    pub(crate) fn inbox<'a>(
        &self,
        core: &'a crate::core::Core,
        now: Instant,
    ) -> super::inbox::Pane<'a> {
        if self.blend(now) < 0.0
            && !self.searching()
            && let Some(host) = core.daemon_host()
        {
            return super::inbox::Pane::Rail(host);
        }
        let (left, top) = if self.searching() {
            (0.0, crate::frame::search::RESULTS_INSET)
        } else {
            (crate::frame::view::TREE_LEFT, 0.0)
        };
        super::inbox::Pane::List(crate::sidebar::view::ThreadViewport { left, top })
    }

    pub(crate) fn take_search_focus(&mut self) -> bool {
        std::mem::take(&mut self.focus_search)
    }

    fn show_search(&mut self, shown: bool, now: Instant, reduced: bool) {
        if self.form.phone() {
            self.focus_search = shown;
            self.show_drawer(shown, now, reduced);
            return;
        }
        let target = f32::from(u8::from(shown && !self.open()));
        if self.search.target().total_cmp(&target).is_eq() {
            return;
        }
        self.search_motion = if target > 0.5 {
            SEARCH_OPEN
        } else {
            SEARCH_CLOSE
        };
        self.focus_search = target > 0.5;
        self.search = self
            .search
            .retarget(target, now, self.search_motion, reduced);
    }

    #[must_use]
    pub(crate) fn wordmark(&self, now: Instant) -> Rows {
        self.wordmark.shown(now)
    }

    #[must_use]
    pub(crate) const fn menu(&self) -> &Menu {
        &self.menu
    }

    pub(crate) fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub(crate) fn refresh_due(&mut self, now: Instant) -> bool {
        let due = self
            .refreshed
            .is_none_or(|last| now.saturating_duration_since(last) >= REFRESH);
        if due {
            self.refreshed = Some(now);
        }
        due
    }

    pub(crate) fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.commands)
    }

    pub fn take_events(&mut self, now: Instant, reduced: bool) -> bool {
        let events: Vec<Event> = self.events.borrow_mut().drain(..).collect();
        let changed = !events.is_empty();
        for event in events {
            self.apply(event, now, reduced);
        }
        changed
    }

    pub fn tick(&mut self, now: Instant, reduced: bool) -> bool {
        let moving = self.animating();
        let face = self.wordmark.face();
        self.wordmark.advance(now, reduced);
        self.width = self.width.settle(now);
        self.search = self.search.settle(now);
        self.drawer = self.drawer.settle(now);
        moving || self.animating() || face != self.wordmark.face()
    }

    #[must_use]
    pub fn animating(&self) -> bool {
        self.resizing() || self.search.running() || self.wordmark.scrambling()
    }

    pub(crate) fn resizing(&self) -> bool {
        self.width.running() || self.drawer.running()
    }

    #[must_use]
    pub(crate) const fn deadline(&self) -> Option<Instant> {
        self.wordmark.deadline()
    }

    fn apply(&mut self, event: Event, now: Instant, reduced: bool) {
        match event {
            Event::Hover(true) => self.wordmark.enter(now, reduced),
            Event::Hover(false) => self.wordmark.leave(now),
            Event::Toggle if self.form.phone() => {
                self.show_drawer(self.drawer.target() < 0.5, now, reduced);
            }
            Event::Toggle if self.duo.is_some() => {}
            Event::Toggle if !self.forced => {
                self.open = !self.open;
                self.search = Glide::Resting(0.0);
                let target = if self.open {
                    OPEN_WIDTH
                } else {
                    COLLAPSED_WIDTH
                };
                self.width = self.width.retarget(target, now, RESIZE, reduced);
            }
            Event::Toggle => {}
            Event::Drawer(shown) => self.show_drawer(shown, now, reduced),
            Event::Search(shown) => self.show_search(shown, now, reduced),
            Event::Account(event) => {
                let effects = self.menu.apply(event);
                if effects
                    .iter()
                    .any(|effect| !matches!(effect, Effect::FlipTheme | Effect::ReadUsage))
                {
                    self.show_drawer(false, now, reduced);
                }
                self.effects.extend(effects);
            }
            Event::Navigate(command) => {
                self.show_search(false, now, reduced);
                self.commands.push(command);
            }
        }
    }
}
