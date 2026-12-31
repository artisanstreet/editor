use super::item::{Entry, Item, Payload, fingerprint, measure};
use super::local::Local;
use super::plan::{Base, Change, Step, plan};
use super::protocol::Incoming;
use forge_store::{AppliedSetting, HeldSetting, Standing};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::BTreeMap;

pub(super) struct Wanted {
    pub key: String,
    pub revision: u32,
    pub item: Item,
    pub entry: Option<String>,
    pub value: Option<Value>,
    pub applied: Option<AppliedSetting>,
}

pub(super) struct Outgoing<'a> {
    pub previous: u32,
    pub item: Item,
    pub key: String,
    pub upload: Option<(String, Payload<'a>)>,
}

impl Outgoing<'_> {
    pub(super) fn refresh(self, values: &BTreeMap<Item, Value>) -> Outgoing<'_> {
        let upload = values.get(&self.item).map(measure);
        Outgoing {
            previous: self.previous,
            item: self.item,
            key: self.key,
            upload,
        }
    }
}

#[derive(Default)]
pub(super) struct Work<'a> {
    pub held: BTreeMap<String, HeldSetting>,
    pub wanted: Vec<Wanted>,
    pub pushes: Vec<Outgoing<'a>>,
}

pub(super) struct Subject<'a> {
    pub held: Option<&'a HeldSetting>,
    pub local: Option<(&'a Item, &'a Value)>,
    pub incoming: Option<Incoming>,
    pub key: String,
}

pub(super) fn subjects<'a>(
    held: &'a BTreeMap<String, HeldSetting>,
    incoming: BTreeMap<String, Incoming>,
    local: BTreeMap<String, (&'a Item, &'a Value)>,
) -> impl Iterator<Item = Subject<'a>> {
    let mut held = held.iter().peekable();
    let mut incoming = incoming.into_iter().peekable();
    let mut local = local.into_iter().peekable();
    std::iter::from_fn(move || {
        let key = [
            held.peek().map(|(key, _)| *key),
            incoming.peek().map(|(key, _)| key),
            local.peek().map(|(key, _)| key),
        ]
        .into_iter()
        .flatten()
        .min()
        .cloned()?;
        Some(Subject {
            held: held
                .next_if(|(name, _)| *name == &key)
                .map(|(_, saved)| saved),
            local: local
                .next_if(|(name, _)| *name == key)
                .map(|(_, value)| value),
            incoming: incoming
                .next_if(|(name, _)| *name == key)
                .map(|(_, change)| change),
            key,
        })
    })
}

fn applied(held: Option<&HeldSetting>) -> Option<&AppliedSetting> {
    match &held?.standing {
        Standing::Applied(applied) => Some(applied),
        Standing::Waiting { applied, .. } => applied.as_ref(),
        Standing::Removed => None,
    }
}

fn base(held: Option<&HeldSetting>) -> Base<'_> {
    match held {
        None => Base::Unknown,
        Some(HeldSetting { revision, standing }) => match standing {
            Standing::Applied(AppliedSetting { fingerprint, .. })
            | Standing::Waiting {
                applied: Some(AppliedSetting { fingerprint, .. }),
                ..
            } => Base::Applied {
                revision: *revision,
                fingerprint,
            },
            Standing::Removed => Base::Removed {
                revision: *revision,
            },
            Standing::Waiting { applied: None, .. } => Base::Unknown,
        },
    }
}

enum Update {
    StillWaiting,
    Check(Option<Incoming>),
}

fn newest(
    local: &Local,
    held: Option<&HeldSetting>,
    incoming: Option<Incoming>,
    has_local: bool,
) -> Update {
    if let Some(fresh) =
        incoming.filter(|next| held.is_none_or(|prior| next.revision > prior.revision))
    {
        return Update::Check(Some(fresh));
    }
    let Some(HeldSetting {
        revision,
        standing: Standing::Waiting { entry, .. },
    }) = held
    else {
        return Update::Check(None);
    };
    if !has_local
        && let Some(text) = entry
        && let Ok(shared) = serde_json::from_str::<Entry<Item, serde::de::IgnoredAny>>(text)
        && local.withholds(&shared.item)
    {
        return Update::StillWaiting;
    }
    Update::Check(Some(Incoming {
        revision: *revision,
        entry: entry.clone(),
    }))
}

impl<'a> Work<'a> {
    fn wait(&mut self, key: String, incoming: Incoming, applied: Option<AppliedSetting>) {
        self.held.insert(
            key,
            HeldSetting {
                revision: incoming.revision,
                standing: Standing::Waiting {
                    entry: incoming.entry,
                    applied,
                },
            },
        );
    }

    pub(super) fn consider(&mut self, local: &Local, subject: Subject<'a>) {
        let Subject {
            key,
            held,
            local: here,
            incoming,
        } = subject;
        let change = match newest(local, held, incoming, here.is_some()) {
            Update::StillWaiting => return,
            Update::Check(change) => change,
        };
        let known = applied(held);
        let decoded = change
            .as_ref()
            .and_then(|change| change.entry.as_deref())
            .map(serde_json::from_str::<Entry>)
            .transpose();
        let shared = match decoded {
            Ok(shared) => shared,
            Err(error) => {
                tracing::debug!(%key, %error, "kept an account setting this version can't read");
                let change = change.expect("invariant: only a change is decoded");
                self.wait(key, change, known.cloned());
                return;
            }
        };
        let Some(item) = here
            .map(|(item, _)| Cow::Borrowed(item))
            .or_else(|| shared.as_ref().map(|entry| Cow::Borrowed(&entry.item)))
            .or_else(|| {
                let item = Item::parse(&known?.name)
                    .expect("invariant: held settings were named by this store");
                Some(Cow::Owned(item))
            })
        else {
            if let Some(Incoming { revision, .. }) = change {
                let standing = Standing::Removed;
                self.held.insert(key, HeldSetting { revision, standing });
            }
            return;
        };
        if local.withholds(&item) {
            if let Some(change) = change {
                self.wait(key, change, known.cloned());
            }
            return;
        }
        let shared_print = shared.as_ref().map(|entry| fingerprint(&entry.value));
        let upload = here.map(|(_, value)| measure(value));
        let remote = change.as_ref().map(|entry| {
            let revision = entry.revision;
            match shared_print.as_deref() {
                Some(fingerprint) => Change::Set {
                    revision,
                    fingerprint,
                },
                None => Change::Removed { revision },
            }
        });
        let step = plan(
            base(held),
            remote,
            upload.as_ref().map(|(print, _)| print.as_str()),
        );
        match step {
            Step::Keep => {}
            Step::Settle { revision } => {
                let (fingerprint, _) =
                    upload.expect("invariant: settling compares a local setting");
                let name = item.name();
                let standing = Standing::Applied(AppliedSetting { name, fingerprint });
                self.held.insert(key, HeldSetting { revision, standing });
            }
            Step::Acknowledge { revision } => {
                let standing = Standing::Removed;
                self.held.insert(key, HeldSetting { revision, standing });
            }
            Step::Apply { revision } | Step::Delete { revision } => self.wanted.push(Wanted {
                key,
                revision,
                item: item.into_owned(),
                entry: change.and_then(|change| change.entry),
                value: shared.map(|entry| entry.value),
                applied: known.cloned(),
            }),
            Step::Push { previous } | Step::Remove { previous } => {
                if let Some(change) = change
                    && held.is_none_or(|held| change.revision > held.revision)
                {
                    self.wait(key.clone(), change, known.cloned());
                }
                self.pushes.push(Outgoing {
                    previous,
                    item: item.into_owned(),
                    key,
                    upload,
                });
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/settings/work.rs"]
mod tests;
