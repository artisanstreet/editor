use crate::composer::draft_pictures::DraftPictures;
use crate::composer::draft_session::DraftHome;
use crate::composer::persistence::UnfinishedDraft;
use crate::composer::shelf::DraftId;
use crate::core::{Core, HostId};
use crate::frame::notice_stack::{Anchor, Fan, Mounting, Notice, Stacks, Trailing, stack};
use crate::ui::theme::ArtisanTheme;
use editor_assets::AssetId;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

const DRAFTS: &str = "sidebar-drafts";
const OFFLINE: &str = "sidebar-offline";
const UNDO: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Fan { offline: bool, spread: bool },
    Open(DraftId),
    Discard(DraftId),
    Undo(DraftId),
    Dismiss(HostId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Open(DraftId),
    Discard(DraftId),
}

#[derive(Debug, Default)]
pub(crate) struct Update {
    pub(crate) requests: Vec<Request>,
    pub(crate) changed: bool,
}

#[derive(Debug)]
struct Discarding {
    draft: DraftId,
    until: Instant,
}

#[derive(Debug, Default)]
pub(crate) struct SidebarNotices {
    actions: Rc<RefCell<Vec<Action>>>,
    drafts: Fan,
    offline: Fan,
    dismissed: BTreeSet<HostId>,
    discarding: Vec<Discarding>,
}

impl SidebarNotices {
    pub(crate) fn dispatch(&mut self, core: &Core, reduced: bool) -> Update {
        let now = core.clock().now();
        self.dismissed
            .retain(|id| core.host(id).is_some_and(crate::sidebar::machines::offline));
        let mut update = Update::default();
        for action in self.actions.take() {
            match action {
                Action::Fan {
                    offline: true,
                    spread,
                } => update.changed |= self.offline.spread(spread, now, reduced),
                Action::Fan {
                    offline: false,
                    spread,
                } => update.changed |= self.drafts.spread(spread, now, reduced),
                Action::Open(draft) => {
                    self.discarding
                        .retain(|discarding| discarding.draft != draft);
                    update.requests.push(Request::Open(draft));
                }
                Action::Discard(draft) => {
                    self.discarding.push(Discarding {
                        draft,
                        until: now + UNDO,
                    });
                    update.changed = true;
                }
                Action::Undo(draft) => {
                    self.discarding
                        .retain(|discarding| discarding.draft != draft);
                    update.changed = true;
                }
                Action::Dismiss(host) => {
                    self.dismissed.insert(host);
                    update.changed = true;
                }
            }
        }
        update.requests.extend(
            self.discarding
                .extract_if(.., |discarding| discarding.until <= now)
                .map(|discarding| Request::Discard(discarding.draft)),
        );
        update.changed |= !update.requests.is_empty();
        update
    }

    pub(crate) fn tick(&mut self, now: Instant, reduced: bool) -> bool {
        self.drafts.tick(now, reduced) | self.offline.tick(now, reduced)
    }

    pub(crate) fn moving(&self) -> bool {
        self.drafts.moving() || self.offline.moving()
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.discarding
            .iter()
            .map(|discarding| discarding.until)
            .min()
    }

    fn act(&self, action: Action) -> Rc<dyn Fn()> {
        let actions = Rc::clone(&self.actions);
        Rc::new(move || actions.borrow_mut().push(action.clone()))
    }

    fn mounting(&self, offline: bool) -> Mounting {
        let actions = Rc::clone(&self.actions);
        let (key, label, anchor) = if offline {
            (OFFLINE, "Unavailable computers", Anchor::Bottom)
        } else {
            (DRAFTS, "Unfinished drafts", Anchor::Top)
        };
        Mounting {
            key,
            label,
            anchor,
            spread: Rc::new(move |spread| {
                actions.borrow_mut().push(Action::Fan { offline, spread });
            }),
        }
    }

    pub(crate) fn view(
        &self,
        theme: &ArtisanTheme,
        core: &Core,
        drafts: &[UnfinishedDraft],
        pictures: &DraftPictures,
        now: Instant,
    ) -> Stacks {
        let drafts = drafts
            .iter()
            .map(|draft| self.draft(theme, core, draft, pictures))
            .collect();
        let offline = core
            .hosts()
            .map(|(_, host)| host)
            .filter(|host| {
                crate::sidebar::machines::offline(host) && !self.dismissed.contains(&host.id)
            })
            .map(|host| Notice {
                key: format!("{OFFLINE}-{}", host.id),
                icon: AssetId::TABLER_ALERT_CIRCLE,
                tint: theme.colors.amber.text,
                text: crate::sidebar::machines::offline_line(host),
                pictures: Vec::new(),
                open: None,
                trailing: Trailing {
                    icon: AssetId::TABLER_X,
                    label: "Dismiss".to_owned(),
                    act: self.act(Action::Dismiss(host.id.clone())),
                },
            })
            .collect();
        Stacks {
            drafts: stack(theme, drafts, &self.drafts, &self.mounting(false), now),
            offline: stack(theme, offline, &self.offline, &self.mounting(true), now),
        }
    }

    fn draft(
        &self,
        theme: &ArtisanTheme,
        core: &Core,
        draft: &UnfinishedDraft,
        pictures: &DraftPictures,
    ) -> Notice {
        let key = format!("{DRAFTS}-{}", draft.id);
        if self
            .discarding
            .iter()
            .any(|discarding| discarding.draft == draft.id)
        {
            return Notice {
                key,
                icon: AssetId::TABLER_TRASH,
                tint: theme.colors.text_muted,
                text: "Draft discarded".to_owned(),
                pictures: Vec::new(),
                open: None,
                trailing: Trailing {
                    icon: AssetId::TABLER_ARROW_BACK_UP,
                    label: "Undo".to_owned(),
                    act: self.act(Action::Undo(draft.id.clone())),
                },
            };
        }
        let reachable = match &draft.home {
            DraftHome::NewThread => true,
            DraftHome::Thread { host, .. } => core
                .host(host)
                .is_none_or(|host| !crate::sidebar::machines::offline(host)),
        };
        Notice {
            key,
            icon: AssetId::TABLER_PENCIL,
            tint: theme.colors.text_muted,
            text: draft.summary.clone(),
            pictures: pictures.of(draft),
            open: reachable.then(|| self.act(Action::Open(draft.id.clone()))),
            trailing: Trailing {
                icon: AssetId::TABLER_X,
                label: "Discard draft".to_owned(),
                act: self.act(Action::Discard(draft.id.clone())),
            },
        }
    }
}

#[cfg(test)]
#[path = "../../tests/shell/sidebar_notices.rs"]
mod tests;
