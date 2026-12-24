use crate::core::Problem;
use crate::ui::dialog::{Dialog, DialogHost};
use crate::ui::kit::{Button, ButtonTone, ProblemNotice, Space, Spaced, TextRole};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua::UiApp;
use aqua_text::StyledSpan;
use aqua_ui::element::{Container, Element};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

pub const COPY: &str = "link-failure-copy";

pub const KEEP_DRAFTS: &str = "unkept-drafts-retry";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopySubject {
    Code,
    Content,
    Color,
    MediaPath,
    Link,
    Text,
}

impl CopySubject {
    const fn noun(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Content => "content",
            Self::Color => "color",
            Self::MediaPath => "media path",
            Self::Link => "link",
            Self::Text => "text",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionFailure {
    Link {
        url: String,
        problem: Problem,
    },
    File {
        path: String,
        problem: Problem,
    },
    Copy {
        subject: CopySubject,
        problem: Problem,
    },
    Search {
        problem: Problem,
    },
    Drafts {
        problem: Problem,
    },
}

impl ActionFailure {
    const fn title(&self) -> &'static str {
        match self {
            Self::Link { .. } => "Couldn't open the link",
            Self::File { .. } => "Couldn't open the file",
            Self::Copy { .. } => "Couldn't copy to the clipboard",
            Self::Search { .. } => "Couldn't search in the browser",
            Self::Drafts { .. } => "Couldn't keep unsaved drafts",
        }
    }

    #[must_use]
    pub const fn problem(&self) -> &Problem {
        match self {
            Self::Link { problem, .. }
            | Self::File { problem, .. }
            | Self::Copy { problem, .. }
            | Self::Search { problem }
            | Self::Drafts { problem } => problem,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Copy,
    KeepDrafts,
    Dismiss,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    CopyUrl(String),
    KeepDrafts,
}

struct Shown {
    host: DialogHost,
    failure: ActionFailure,
}

#[derive(Default)]
pub struct ActionFailureDialog {
    failure: Option<ActionFailure>,
    drafts_seen: Option<u64>,
    shown: Option<Shown>,
    events: Rc<RefCell<VecDeque<Event>>>,
}

impl std::fmt::Debug for ActionFailureDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionFailureDialog")
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}

impl ActionFailureDialog {
    pub fn file(&mut self, path: &str, error: &dyn std::error::Error) {
        let explanation = diagnostics::chain(error);
        let problem = Problem::new(format!("{}.", explanation.trim_end_matches('.')));
        tracing::warn!(error = problem.headline(), "could not open file");
        self.failure = Some(ActionFailure::File {
            path: path.to_owned(),
            problem,
        });
    }

    pub fn link(&mut self, url: String, error: &dyn std::error::Error) {
        let problem = Problem::caused_by("The browser didn't start.", error);
        tracing::warn!(error = problem.detail(), "could not open URL");
        self.failure = Some(ActionFailure::Link { url, problem });
    }

    pub fn copy(&mut self, subject: CopySubject, error: &dyn std::error::Error) {
        let problem = Problem::caused_by(format!("The {} wasn't copied.", subject.noun()), error);
        tracing::warn!(
            error = problem.detail(),
            what = subject.noun(),
            "could not copy to the clipboard"
        );
        self.failure = Some(ActionFailure::Copy { subject, problem });
    }

    pub(crate) fn search(&mut self, error: &dyn std::error::Error) {
        let problem = Problem::caused_by("The browser didn't start.", error);
        tracing::warn!(error = problem.detail(), "could not search in the browser");
        self.failure = Some(ActionFailure::Search { problem });
    }

    pub fn offer_drafts(
        &mut self,
        held: Option<crate::composer::persistence::UnkeptDrafts>,
    ) -> bool {
        match (held, &mut self.failure) {
            (None, Some(ActionFailure::Drafts { .. })) => {
                self.failure = None;
                true
            }
            (Some(unkept), _) if Some(unkept.generation) != self.drafts_seen => {
                self.show_drafts(unkept);
                true
            }
            (Some(unkept), Some(ActionFailure::Drafts { problem })) => {
                let changed = *problem != unkept.problem;
                *problem = unkept.problem;
                changed
            }
            (
                _,
                None
                | Some(
                    ActionFailure::Link { .. }
                    | ActionFailure::File { .. }
                    | ActionFailure::Copy { .. }
                    | ActionFailure::Search { .. },
                ),
            ) => false,
        }
    }

    pub fn retried_drafts(&mut self, unkept: Option<crate::composer::persistence::UnkeptDrafts>) {
        if let Some(unkept) = unkept {
            self.show_drafts(unkept);
        }
    }

    fn show_drafts(&mut self, unkept: crate::composer::persistence::UnkeptDrafts) {
        self.drafts_seen = Some(unkept.generation);
        self.failure = Some(ActionFailure::Drafts {
            problem: unkept.problem,
        });
    }

    #[must_use]
    pub const fn failure(&self) -> Option<&ActionFailure> {
        self.failure.as_ref()
    }

    pub fn drain(&mut self, ui: &mut UiApp) -> Option<Effect> {
        let events = std::mem::take(&mut *self.events.borrow_mut());
        let mut effect = None;
        for event in events {
            match (event, self.failure.take()) {
                (Event::Copy, Some(ActionFailure::Link { url, .. })) => {
                    effect = Some(Effect::CopyUrl(url));
                }
                (Event::KeepDrafts, Some(ActionFailure::Drafts { .. })) => {
                    effect = Some(Effect::KeepDrafts);
                }
                (
                    Event::Copy,
                    Some(
                        ActionFailure::File { .. }
                        | ActionFailure::Copy { .. }
                        | ActionFailure::Search { .. }
                        | ActionFailure::Drafts { .. },
                    ),
                )
                | (
                    Event::KeepDrafts,
                    Some(
                        ActionFailure::Link { .. }
                        | ActionFailure::File { .. }
                        | ActionFailure::Copy { .. }
                        | ActionFailure::Search { .. },
                    ),
                )
                | (Event::Dismiss, Some(_))
                | (_, None) => {}
            }
        }
        if self.failure.is_none() {
            self.close(ui);
        }
        effect
    }

    pub fn tear_down(&mut self, ui: &mut UiApp) {
        if let Some(ActionFailure::Drafts { .. }) = self.failure {
            self.drafts_seen = None;
        }
        self.close(ui);
    }

    fn close(&mut self, ui: &mut UiApp) {
        self.failure = None;
        self.dispose(ui);
        self.events.borrow_mut().clear();
    }

    fn dispose(&mut self, ui: &mut UiApp) {
        if let Some(shown) = self.shown.take() {
            shown.host.dispose(ui);
        }
    }

    pub fn mount(&mut self, ui: &mut UiApp, theme: &ArtisanTheme) {
        let Some(failure) = &self.failure else {
            return;
        };
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.host.is_open(ui) && shown.failure == *failure)
        {
            return;
        }
        let failure = failure.clone();
        self.dispose(ui);
        let Some(owner) = ui.find_debug_selector("workspace-root") else {
            return;
        };
        let dismiss = Rc::clone(&self.events);
        let dialog = Dialog::new(
            "action-failure",
            *theme,
            failure.title(),
            content(theme, &failure, Rc::clone(&self.events)),
        )
        .max_width(480.0);
        let dialog = match &failure {
            ActionFailure::File { .. } => dialog.stacked(),
            ActionFailure::Link { .. }
            | ActionFailure::Copy { .. }
            | ActionFailure::Search { .. }
            | ActionFailure::Drafts { .. } => dialog,
        }
        .on_dismiss(move |_| dismiss.borrow_mut().push_back(Event::Dismiss));
        match DialogHost::open(ui, owner, dialog) {
            Ok(host) => self.shown = Some(Shown { host, failure }),
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not show the action failure");
            }
        }
    }
}

fn content(
    theme: &ArtisanTheme,
    failure: &ActionFailure,
    events: Rc<RefCell<VecDeque<Event>>>,
) -> Element {
    let explained = || {
        Container::column()
            .spaced(Space::S8)
            .child(ProblemNotice::new("action-failure-problem", *theme, failure.problem()).build())
    };
    match failure {
        ActionFailure::File { path, problem } => file_explanation(theme, path, problem.headline()),
        ActionFailure::Link { url, .. } => explained()
            .child(TextRole::Code.text(theme, url.clone()).wrap(true).build())
            .child(
                Button::text(COPY, *theme, ButtonTone::Primary, "Copy link")
                    .on_activate(move |_| events.borrow_mut().push_back(Event::Copy))
                    .build(),
            )
            .build(),
        ActionFailure::Drafts { .. } => explained()
            .child(
                Button::text(KEEP_DRAFTS, *theme, ButtonTone::Primary, "Try again")
                    .on_activate(move |_| events.borrow_mut().push_back(Event::KeepDrafts))
                    .build(),
            )
            .build(),
        ActionFailure::Copy { .. } | ActionFailure::Search { .. } => explained().build(),
    }
}

fn file_explanation(theme: &ArtisanTheme, path: &str, sentence: &str) -> Element {
    let span = |text: &str, role: TextRole, color: Oklch| {
        let color = color.to_reference_text_color();
        StyledSpan::new(text, role.style(theme)).hsl_color([
            color.hue_degrees,
            color.saturation,
            color.lightness,
            color.alpha,
        ])
    };
    let plain = |text| span(text, TextRole::Label, theme.colors.text);
    let spans = match sentence.split_once(path) {
        Some((before, after)) => vec![
            plain(before),
            span(path, TextRole::Code, theme.colors.text_muted),
            plain(after),
        ],
        None => vec![plain(sentence)],
    };
    TextRole::Label
        .text(theme, "")
        .spans(spans)
        .wrap(true)
        .build()
}
