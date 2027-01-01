use super::super::{
    search::{Detail, Row, Section},
    ui,
    view::ViewAction,
};
use super::Action;
use aqua_ui::element::Element;
use artisan_api::desktop::computer::{Admission, Allowed, EXTENSION, Report, State};
use editor_core::{
    Problem,
    delivery::Delivery,
    desktop::{Step, ThisComputer},
    runtime::{self, AbortOnDropHandle},
};
use editor_ui::{kit::ButtonTone, switch::Switch, theme::ArtisanTheme};
use std::{num::NonZeroUsize, rc::Rc, time::Duration};

const AGAIN: Duration = Duration::from_secs(2);

enum Update {
    Checked(Result<Report, Problem>),
    Changed(Result<(), Problem>),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Unchecked,
    Known(Report),
    Unreadable(Problem),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Watcher {
    Page,
    Onboarding,
}

pub(crate) struct Computer {
    standing: Standing,
    working: Option<Step>,
    problem: Option<Problem>,
    watcher: Option<Watcher>,
    updates: Delivery<Update>,
    check: Option<AbortOnDropHandle<()>>,
    change: Option<AbortOnDropHandle<()>>,
}

impl Computer {
    pub(crate) fn new(wake: aqua::mailbox::Sender<()>) -> Self {
        Self {
            standing: Standing::Unchecked,
            working: None,
            problem: None,
            watcher: None,
            updates: Delivery::with_wake(
                NonZeroUsize::new(4).expect("invariant: the update capacity is positive"),
                wake,
            ),
            check: None,
            change: None,
        }
    }

    pub(crate) fn show(&mut self, shown: bool, computer: ThisComputer) {
        match (self.watcher, shown) {
            (None, true) => {
                self.watcher = Some(Watcher::Page);
                self.check(computer);
            }
            (Some(Watcher::Page), false) => self.leave(),
            (Some(_), true) | (Some(Watcher::Onboarding) | None, false) => {}
        }
    }

    pub(crate) fn onboard(&mut self, computer: ThisComputer) {
        self.watcher = Some(Watcher::Onboarding);
        self.check(computer);
    }

    pub(crate) fn leave(&mut self) {
        self.watcher = None;
        self.check = None;
    }

    pub(crate) fn awaits_setup(&self) -> bool {
        matches!(&self.standing, Standing::Known(report) if report.awaits_setup())
    }

    fn check(&mut self, computer: ThisComputer) {
        let updates = self.updates.sender();
        self.check = Some(AbortOnDropHandle::new(runtime::runtime().spawn(
            async move {
                loop {
                    let checked = computer.check().await.map_err(|error| {
                        Problem::caused_by(
                            "Couldn't check remote desktop on this computer.",
                            &error,
                        )
                    });
                    let waiting = matches!(&checked, Ok(report) if report.awaits_permission());
                    updates.offer(Update::Checked(checked)).await;
                    if !waiting {
                        return;
                    }
                    if let Err(error) = runtime::sleep(AGAIN).await {
                        tracing::warn!(%error, "wait before checking remote desktop again");
                        return;
                    }
                }
            },
        )));
    }

    pub(super) fn change(&mut self, computer: ThisComputer, step: Step) {
        if self.working.is_some() {
            return;
        }
        self.working = Some(step);
        self.problem = None;
        self.check = None;
        let updates = self.updates.sender();
        self.change = Some(AbortOnDropHandle::new(runtime::runtime().spawn(
            async move {
                let changed = computer
                    .change(step)
                    .await
                    .map_err(|error| Problem::caused_by(refusal(step), &error));
                updates.offer(Update::Changed(changed)).await;
            },
        )));
    }

    pub(crate) fn drain(&mut self, computer: impl FnOnce() -> ThisComputer) -> bool {
        let updates = self.updates.drain();
        let any = !updates.is_empty();
        let mut changed = false;
        for update in updates {
            match update {
                Update::Checked(Ok(report)) => self.standing = Standing::Known(report),
                Update::Checked(Err(problem)) => self.standing = Standing::Unreadable(problem),
                Update::Changed(result) => {
                    self.working = None;
                    self.problem = result.err();
                    changed = true;
                }
            }
        }
        if changed && self.watcher.is_some() {
            self.check(computer());
        }
        any
    }

    pub(crate) fn section(
        &self,
        theme: &ArtisanTheme,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) -> Section<Element> {
        Section::rows("This computer", self.rows(theme, emit))
    }

    fn rows(&self, theme: &ArtisanTheme, emit: &Rc<dyn Fn(ViewAction)>) -> Vec<Row<Element>> {
        let (words, offer) = summary(&self.standing);
        let control = self
            .working
            .map(|step| {
                ui::button(
                    theme,
                    "desktop-computer-working",
                    progress(step),
                    ButtonTone::Neutral,
                    true,
                    || {},
                )
            })
            .or_else(|| offer.map(|offer| offered(theme, offer, emit)));
        let mut rows = vec![Row::described(
            EXTENSION,
            "extension service set up install permission allow screen recording control",
            words,
            Detail::Shown,
            control,
        )];
        if let Standing::Known(Report {
            state: State::Running | State::Stopped,
            access,
            ..
        }) = &self.standing
        {
            rows.extend(access.map(|access| self.admission(theme, access, emit)));
            rows.push(Row::setting(
                "Remove from this computer",
                "uninstall",
                self.button(
                    theme,
                    "desktop-computer-remove",
                    "Remove",
                    Step::Remove,
                    emit,
                ),
            ));
        }
        rows.extend(self.problem.as_ref().map(|problem| {
            Row::Accompanying(ui::block(
                ui::problem(theme, "desktop-computer-problem", problem).build(),
            ))
        }));
        rows
    }

    fn button(
        &self,
        theme: &ArtisanTheme,
        key: &'static str,
        label: &'static str,
        step: Step,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) -> Element {
        let send = Rc::clone(emit);
        ui::button(
            theme,
            key,
            label,
            ButtonTone::Neutral,
            self.working.is_some(),
            move || send(ViewAction::Desktop(Action::Computer(step))),
        )
    }

    fn admission(
        &self,
        theme: &ArtisanTheme,
        access: Admission,
        emit: &Rc<dyn Fn(ViewAction)>,
    ) -> Row<Element> {
        let send = Rc::clone(emit);
        let toggle = Switch::new(
            "desktop-computer-ask",
            *theme,
            access == Admission::Ask,
            "Ask before each connection",
        )
        .disabled(self.working.is_some())
        .on_change(move |ask| {
            let access = if ask {
                Admission::Ask
            } else {
                Admission::Unattended
            };
            send(ViewAction::Desktop(Action::Computer(Step::Admit(access))));
        })
        .build();
        Row::described(
            "Ask before each connection",
            "unattended approve access",
            match access {
                Admission::Ask => "Someone at this computer must allow every connection.",
                Admission::Unattended => {
                    "Computers signed in to your account can connect when nobody is here."
                }
            },
            Detail::Shown,
            Some(toggle),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Offer {
    label: &'static str,
    step: Step,
}

fn offered(theme: &ArtisanTheme, offer: Offer, emit: &Rc<dyn Fn(ViewAction)>) -> Element {
    let send = Rc::clone(emit);
    ui::button(
        theme,
        "desktop-computer-offer",
        offer.label,
        ButtonTone::Primary,
        false,
        move || send(ViewAction::Desktop(Action::Computer(offer.step))),
    )
}

const fn progress(step: Step) -> &'static str {
    match step {
        Step::SetUp => "Setting up…",
        Step::AskForPermissions => "Asking…",
        Step::Admit(_) => "Changing…",
        Step::Remove => "Removing…",
    }
}

const fn refusal(step: Step) -> &'static str {
    match step {
        Step::SetUp => "Couldn't set up remote desktop on this computer.",
        Step::AskForPermissions => "Couldn't ask for the missing permissions.",
        Step::Admit(_) => "Couldn't change who may connect.",
        Step::Remove => "Couldn't remove remote desktop from this computer.",
    }
}

fn summary(standing: &Standing) -> (String, Option<Offer>) {
    let set_up = |label| {
        Some(Offer {
            label,
            step: Step::SetUp,
        })
    };
    let report = match standing {
        Standing::Unchecked => return ("Checking this computer…".to_owned(), None),
        Standing::Unreadable(problem) => return (problem.to_string(), None),
        Standing::Known(report) => report,
    };
    let version = report
        .version
        .as_ref()
        .map_or_else(String::new, |version| format!("Version {version}. "));
    match (report.state, report.allowed) {
        (State::OnWindows, _) => (
            "Set this up from Artisan Editor on Windows. Forge inside WSL has no desktop of its own."
                .to_owned(),
            None,
        ),
        (State::NotInstalled, _) if report.can_install => (
            "Use this computer from your other ones, also when it is locked or signed out. Setup asks for every permission it needs right away."
                .to_owned(),
            set_up("Set up"),
        ),
        (State::NotInstalled, _) => (
            "Install Forge on this computer to use it from your other ones.".to_owned(),
            None,
        ),
        (State::Stopped, _) => (format!("{version}The service has stopped."), set_up("Repair")),
        (State::Running, _) if report.needs_update => (
            format!("{version}It doesn't match the installed Forge."),
            set_up("Update"),
        ),
        (State::Running, Allowed::Fully) => {
            (format!("{version}Ready for your other computers."), None)
        }
        (State::Running, Allowed::OnlyToShow) => (
            format!("{version}macOS doesn't let it use the keyboard and pointer yet."),
            Some(Offer {
                label: "Allow",
                step: Step::AskForPermissions,
            }),
        ),
        (State::Running, Allowed::NotToShow) => (
            format!("{version}macOS doesn't let it show this screen yet."),
            Some(Offer {
                label: "Allow",
                step: Step::AskForPermissions,
            }),
        ),
    }
}

#[cfg(test)]
#[path = "../../../tests/settings/desktops/computer.rs"]
mod tests;
