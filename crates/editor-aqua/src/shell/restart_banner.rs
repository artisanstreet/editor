use super::cache_banner::{self, Dismissals, Warned};
use super::host::Shell;
use crate::composer::controller::ComposerTarget;
use crate::ui::carved::button::{CarvedButton, Content, Tone};
use crate::ui::chrome::glide::{CubicBezier, Glide, Transition};
use crate::ui::hint_card::{Phrase, phrase_text};
use crate::ui::kit::{HitArea, Inset, Space, Spaced, Surface, TextRole};
use crate::ui::theme::ArtisanTheme;
use aqua_core::{LiveRegion, Role};
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::Timestamp;
use editor_assets::AssetId;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

const SLIDE: Transition = Transition {
    duration: Duration::from_millis(260),
    easing: CubicBezier::new(0.22, 1.0, 0.36, 1.0),
};

const REAR_PEEK: Space = Space::S14;
const REAR_SCALE: f32 = 0.95;
const REAR_SIZE: Length = Length::Pct(REAR_SCALE * 100.0);

enum Action {
    Dismiss(Warned),
    Cancel(Warned, Timestamp),
    Hover(Warned, bool),
}

#[derive(Default)]
pub(super) struct Stack {
    actions: Rc<RefCell<Vec<Action>>>,
    dismissed: Dismissals,
    slide: Option<(Warned, Glide)>,
}

impl Stack {
    pub(super) fn dispatch(&mut self, shell: &Shell, reduced: bool) -> bool {
        if self.actions.borrow().is_empty() {
            return false;
        }
        let mut hover = None;
        let mut changed = false;
        for action in self.actions.take() {
            match action {
                Action::Hover(target, inside) => hover = Some((target, inside)),
                Action::Dismiss(target) => {
                    self.dismissed.insert(target);
                    changed = true;
                }
                Action::Cancel(target, due) => cancel(shell, &target, due),
            }
        }
        let Some((owner, inside)) = hover else {
            return changed;
        };
        let current = self
            .slide
            .as_ref()
            .filter(|(target, _)| *target == owner)
            .map_or(Glide::Resting(0.0), |(_, glide)| *glide);
        if inside == (current.target() > 0.0) {
            return changed;
        }
        let now = shell.core.clock().now();
        let to = if inside { 1.0 } else { 0.0 };
        self.slide = Some((owner, current.retarget(to, now, SLIDE, reduced)));
        true
    }

    pub(super) fn tick(&mut self, now: Instant, reduced: bool) -> bool {
        let Some((_, glide)) = &mut self.slide else {
            return false;
        };
        if !glide.running() {
            return false;
        }
        *glide = if reduced {
            Glide::Resting(glide.target())
        } else {
            glide.settle(now)
        };
        true
    }

    pub(super) fn view(
        &self,
        theme: &ArtisanTheme,
        target: Warned,
        due: Option<Timestamp>,
        cache: Option<Element>,
        ui: &aqua::UiApp,
        now: Instant,
    ) -> Option<Element> {
        let Some(due) = due.filter(|_| !self.dismissed.hides(&target)) else {
            return cache;
        };
        let front = self.card(theme, &target, due);
        let Some(cache) = cache else {
            return Some(front);
        };
        let front = front.style(crate::ui::kit::surface::stack_shadow(theme));
        let glide = self
            .slide
            .as_ref()
            .filter(|(owner, _)| owner == &target)
            .map_or(Glide::Resting(0.0), |(_, glide)| *glide);
        let stack = if glide.running() {
            Self::sliding(ui, front, cache, glide.value(now, SLIDE))
        } else if glide.target() > 0.0 {
            Container::column()
                .child(front)
                .spaced(Space::from(Inset::Frame))
                .child(cache)
        } else {
            self.collapsed(theme, &target, front)
        };
        let actions = Rc::clone(&self.actions);
        Some(
            stack
                .build()
                .with_key("thread-notices")
                .on_hover_change(move |inside| {
                    actions
                        .borrow_mut()
                        .push(Action::Hover(target.clone(), inside));
                }),
        )
    }

    fn sliding(ui: &aqua::UiApp, front: Element, cache: Element, progress: f32) -> Container {
        let size = super::wheel::keyed_node(ui, cache_banner::BANNER_KEY)
            .and_then(|node| ui.tree().pre_transform_rect(node));
        let height = size.map_or(0.0, |rect| rect.h);
        let scale = (1.0 - REAR_SCALE).mul_add(progress, REAR_SCALE);
        let shift = size.map_or(0.0, |rect| rect.w * (1.0 - scale) * 0.5);
        let gap = (Inset::Frame.px() - REAR_PEEK.px()).mul_add(progress, REAR_PEEK.px());
        let transform = aqua_core::Transform2D::scale(scale, scale).then(
            aqua_core::Transform2D::translate(shift, height * (1.0 - scale)),
        );
        let rear = cache
            .style(
                Style::new()
                    .absolute_at(Some(0.0), None, Some(0.0), Some(0.0))
                    .transform(transform),
            )
            .exclude_from_hit_testing();
        Container::column()
            .child(
                Container::column()
                    .style(
                        Style::new()
                            .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                            .clip(true),
                    )
                    .child(rear)
                    .build(),
            )
            .child(front)
            .child(
                Container::column()
                    .height(Length::Px(height.mul_add(progress, gap)))
                    .build(),
            )
    }

    fn collapsed(&self, theme: &ArtisanTheme, target: &Warned, front: Element) -> Container {
        let actions = Rc::clone(&self.actions);
        let show = target.clone();
        let rear = Container::column()
            .style(
                Style::new()
                    .absolute_at(Some(0.0), Some(REAR_PEEK.px()), Some(0.0), Some(0.0))
                    .align(aqua_ui::AlignItems::CENTER)
                    .justify(aqua_ui::JustifyContent::CENTER),
            )
            .child(
                Surface::Inset
                    .build(theme, Vec::new())
                    .style(Style::new().width(REAR_SIZE).height(REAR_SIZE)),
            )
            .build();
        let preview = HitArea::new(
            "show-cache-warning",
            theme,
            Role::Button,
            "Show cache warning",
        )
        .on_activate(move || actions.borrow_mut().push(Action::Hover(show.clone(), true)))
        .build()
        .style(Style::new().height(Length::Px(REAR_PEEK.px())));
        Container::column().child(rear).child(front).child(preview)
    }

    fn card(&self, theme: &ArtisanTheme, target: &Warned, due: Timestamp) -> Element {
        let dismiss = Rc::clone(&self.actions);
        let close = target.clone();
        let heading = cache_banner::heading(
            theme,
            "Restart scheduled",
            AssetId::ARTISAN_CLOCK,
            theme.colors.text,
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
            Tone::Horizon,
            Content::Label("Cancel scheduled restart".into()),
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
            .child(button)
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
