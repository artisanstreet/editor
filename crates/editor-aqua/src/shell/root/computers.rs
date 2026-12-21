mod view;

#[cfg(not(target_arch = "wasm32"))]
pub(super) use view::{body, frame};

use crate::core::{Artwork, Core, ForgePath, HostId, HostInstance, Screen, SettingsPage};
use crate::ui::theme::ArtisanTheme;
use aqua::images::ImageAssets;
use aqua_core::ImageRef;
use aqua_ui::element::Element;
use artisan_api::desktop::Support;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet, hash_map::Entry},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

#[derive(Default)]
pub(super) struct Grid {
    pictures: HashMap<Artwork, ImageRef>,
    action: Rc<Cell<Option<Action>>>,
}

struct Computer {
    id: HostId,
    name: String,
    connection: Connection,
}

enum Connection {
    Online {
        instance: HostInstance,
        path: ForgePath,
        desktop: Support,
    },
    Connecting,
    RelayDisabled,
    Offline,
}

impl Connection {
    fn unsupported(&self) -> bool {
        matches!(
            self,
            Self::Online {
                desktop: Support::Unsupported,
                ..
            }
        )
    }
}

enum Action {
    Manage,
    Connect(HostId),
    Open(HostId, HostInstance, Destination),
}

#[derive(Clone, Copy)]
enum Destination {
    Thread,
    #[cfg(not(target_arch = "wasm32"))]
    Desktop,
}

impl Grid {
    pub(super) fn dispatch(&self, core: &mut Core) -> bool {
        let Some(action) = self.action.take() else {
            return false;
        };
        if !matches!(core.screen(), Screen::Computers) {
            return false;
        }
        match action {
            Action::Manage => core.navigate(Screen::Settings(SettingsPage::Hosts)),
            Action::Connect(host) => core.connect_machine(&host.0),
            Action::Open(host, instance, destination) => {
                if core
                    .host_if_instance(&host, instance)
                    .is_some_and(crate::core::HostData::is_live)
                {
                    core.navigate(match destination {
                        Destination::Thread => Screen::NewThread {
                            host,
                            project: None,
                        },
                        #[cfg(not(target_arch = "wasm32"))]
                        Destination::Desktop => Screen::RemoteDesktop { host },
                    });
                }
            }
        }
        true
    }

    pub(super) fn build(
        &mut self,
        core: &Core,
        theme: &ArtisanTheme,
        assets: &ImageAssets,
        width: f32,
    ) -> Element {
        let computers = computers(core);
        let mut used = HashSet::new();
        let cards = computers
            .iter()
            .map(|computer| {
                let artwork = wallpaper(&computer.id, &mut used);
                let picture = self.picture(assets, artwork);
                view::card(theme, computer, picture, &self.action)
            })
            .collect::<Vec<_>>();
        let note = if cfg!(target_arch = "wasm32") {
            Some("To control a remote desktop, open Computers in the native Artisan Editor app.")
        } else if computers
            .iter()
            .any(|computer| computer.connection.unsupported())
        {
            Some(
                "Remote desktop needs a signed-in Windows or Wayland desktop, or an Apple silicon Mac with Artisan Screen.",
            )
        } else {
            None
        };
        view::page(theme, width, cards, &self.action, note)
    }

    fn picture(&mut self, assets: &ImageAssets, artwork: Artwork) -> Option<ImageRef> {
        match self.pictures.entry(artwork) {
            Entry::Occupied(entry) => Some(entry.get().clone()),
            Entry::Vacant(entry) => match crate::frame::imprint::thumbnail(assets, artwork) {
                Ok(image) => Some(entry.insert(image).clone()),
                Err(error) => {
                    tracing::warn!(?artwork, error = %diagnostics::chain(&error), "could not show the computer artwork");
                    None
                }
            },
        }
    }
}

fn wallpaper(id: &HostId, used: &mut HashSet<Artwork>) -> Artwork {
    if used.len() == Artwork::ALL.len() {
        used.clear();
    }
    let mut hash = DefaultHasher::new();
    id.hash(&mut hash);
    let start = usize::try_from(hash.finish() % Artwork::ALL.len() as u64)
        .expect("invariant: a wallpaper index fits the bundled artwork list");
    Artwork::ALL
        .into_iter()
        .cycle()
        .skip(start)
        .take(Artwork::ALL.len())
        .find(|artwork| used.insert(*artwork))
        .expect("invariant: each group of computers has unused artwork")
}

fn computers(core: &Core) -> Vec<Computer> {
    let enrolled = core
        .account()
        .machines()
        .into_iter()
        .map(|machine| (HostId(machine.id), machine.label));
    let paired = core
        .hosts()
        .map(|(_, host)| (host.id.clone(), host.name.clone()));
    let mut seen = HashSet::new();
    enrolled
        .chain(paired)
        .filter(|(id, _)| seen.insert(id.clone()))
        .map(|(id, name)| {
            let connection = match core.host(&id) {
                Some(host) if host.is_live() => Connection::Online {
                    instance: host.instance(),
                    path: host.client.path(),
                    desktop: host.desktop,
                },
                _ if core.machine_connecting(&id.0) => Connection::Connecting,
                _ if core.machine_relay_disabled(&id) => Connection::RelayDisabled,
                _ => Connection::Offline,
            };
            Computer {
                id,
                name,
                connection,
            }
        })
        .collect()
}

pub(super) fn route(path: ForgePath) -> &'static str {
    match path {
        ForgePath::SameMachine => "Direct connection",
        ForgePath::Lan => "Local network",
        ForgePath::Overlay => "Private network",
        ForgePath::Public => "Direct over the internet",
        ForgePath::Relay => "Connected via ADR",
    }
}
