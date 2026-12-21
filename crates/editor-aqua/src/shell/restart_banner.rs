use super::cache_banner::{self, Dismissals, Warned};
use super::host::Shell;
use crate::composer::controller::ComposerTarget;
use crate::ui::carved::button::{CarvedButton, Content, Tone};
use crate::ui::hint_card::{Phrase, phrase_text};
use crate::ui::kit::surface::band::Band;
use crate::ui::kit::{HitArea, Space, Spaced, Surface, TextRole};
use crate::ui::theme::ArtisanTheme;
use aqua_core::{LiveRegion, Role};
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::Timestamp;
use editor_assets::AssetId;
use std::cell::RefCell;
use std::rc::Rc;

enum Action {
    Dismiss(Warned),
    Cancel(Warned, Timestamp),
    Hover(Option<Warned>),
}

#[derive(Default)]
pub(super) struct Stack {
    actions: Rc<RefCell<Vec<Action>>>,
    dismissed: Dismissals,
    expanded: Option<Warned>,
}

impl Stack {
    pub(super) fn dispatch(&mut self, shell: &Shell) -> bool {
        if self.actions.borrow().is_empty() {
            return false;
        }
        let previous = self.expanded.clone();
        let mut changed = false;
        for action in self.actions.take() {
            match action {
                Action::Hover(target) => self.expanded = target,
                Action::Dismiss(target) => {
                    self.dismissed.insert(target);
                    changed = true;
                }
                Action::Cancel(target, due) => cancel(shell, &target, due),
            }
        }
        changed || previous != self.expanded
    }

    pub(super) fn view(
        &self,
        theme: &ArtisanTheme,
        target: Warned,
        due: Option<Timestamp>,
        cache: Option<Element>,
    ) -> Option<Element> {
        let Some(due) = due.filter(|_| !self.dismissed.hides(&target)) else {
            return cache;
        };
        let front = self.card(theme, &target, due);
        let Some(cache) = cache else {
            return Some(front);
        };
        let mut stack = Container::column().child(front);
        if self.expanded.as_ref() == Some(&target) {
            stack = stack.spaced(Space::S8).child(cache);
        } else {
            let actions = Rc::clone(&self.actions);
            let show = target.clone();
            let peek = HitArea::new(
                "show-cache-warning",
                theme,
                Role::Button,
                "Show cache warning",
            )
            .child(
                Surface::Inset.build(theme, Vec::new()).style(
                    Style::new()
                        .height(Length::Px(Space::S24.px()))
                        .width(Length::Pct(100.0)),
                ),
            )
            .on_activate(move || actions.borrow_mut().push(Action::Hover(Some(show.clone()))))
            .build()
            .style(Style::new().height(Length::Px(Space::S24.px())));
            stack = stack.child(
                Container::column()
                    .clip(true)
                    .height(Length::Px(Space::S12.px()))
                    .style(
                        Band::Middle
                            .inset(Space::S12.px())
                            .apply_padding(Style::new().justify(aqua_ui::JustifyContent::END)),
                    )
                    .child(peek.style(Style::new().flex_shrink(0.0)))
                    .build(),
            );
        }
        let actions = Rc::clone(&self.actions);
        Some(
            stack
                .build()
                .with_key("thread-notices")
                .on_hover_change(move |inside| {
                    actions
                        .borrow_mut()
                        .push(Action::Hover(inside.then(|| target.clone())));
                }),
        )
    }

    fn card(&self, theme: &ArtisanTheme, target: &Warned, due: Timestamp) -> Element {
        let dismiss = Rc::clone(&self.actions);
        let close = target.clone();
        let heading = cache_banner::heading(
            theme,
            "Restart scheduled",
            AssetId::TABLER_REFRESH,
            theme.colors.banner_info.text,
            "restart-dismiss",
            move || dismiss.borrow_mut().push(Action::Dismiss(close.clone())),
        );
        let time = crate::ui::local_time::time_and_date(due);
        let message = match time {
            Some(time) => vec![
                Phrase::Muted("This run resumes at ".into()),
                Phrase::Strong(time),
                Phrase::Muted(".".into()),
            ],
            None => vec![Phrase::Muted(
                "Artisan will resume this run automatically.".into(),
            )],
        };
        let actions = Rc::clone(&self.actions);
        let cancel = target.clone();
        let button = CarvedButton::new(
            "restart-cancel",
            *theme,
            Tone::Secondary,
            Content::Label("Don't restart".into()),
        )
        .on_activate(move |_| {
            actions
                .borrow_mut()
                .push(Action::Cancel(cancel.clone(), due));
        })
        .build();
        let content = Container::column()
            .padded(Space::S8)
            .spaced(Space::S8)
            .child(heading)
            .child(phrase_text(theme, TextRole::Label, &message))
            .child(Container::row().child(button).build())
            .build();
        Surface::Inset
            .build(theme, vec![content])
            .with_key("restart-banner")
            .aria_live(LiveRegion::Polite)
    }
}

fn cancel(shell: &Shell, target: &Warned, due: Timestamp) {
    let Some(host) = shell.core.host(&target.host) else {
        return;
    };
    let Some(owner) = shell
        .entry
        .workspace()
        .and_then(|workspace| workspace.composer())
    else {
        return;
    };
    let mut composer = owner.controller.borrow_mut();
    if matches!(&composer.target, ComposerTarget::Thread { host, thread }
        if *host == target.host && *thread == target.thread)
        && host
            .runs
            .get(&target.thread)
            .is_some_and(|run| run.id == target.run)
        && host
            .threads
            .get(&target.thread)
            .and_then(|thread| thread.parked_until)
            == Some(due)
    {
        composer.unpark(host);
    }
}
