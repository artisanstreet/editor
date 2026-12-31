use artisan_api::ProjectId;
use editor_core::{Core, HostData, HostId, HostSwitch};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Member {
    pub host: HostId,
    pub project: ProjectId,
    pub name: String,
    pub path: String,
    pub repository: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupKey(String);

impl GroupKey {
    #[must_use]
    pub fn folder(host: &HostId, project: &ProjectId) -> Self {
        Self(format!("folder:{host}:{project}"))
    }
}

impl std::fmt::Display for GroupKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub key: GroupKey,
    pub label: String,
    pub remote: bool,
}

impl Group {
    pub(crate) fn alone(member: &Member) -> Self {
        let cluster = Cluster::of(member.clone());
        cluster.named(cluster.label())
    }
}

#[derive(Debug)]
enum Identity {
    Repository { remote: String, url: String },
    Folder { name: String, path: String },
}

#[derive(Debug)]
struct Cluster {
    identity: Identity,
    names: BTreeSet<String>,
    members: Vec<Member>,
}

impl Cluster {
    fn of(member: Member) -> Self {
        let identity = match &member.repository {
            Some(url) => Identity::Repository {
                remote: remote_key(url),
                url: url.clone(),
            },
            None => Identity::Folder {
                name: member.name.clone(),
                path: member.path.clone(),
            },
        };
        let mut cluster = Self {
            identity,
            names: BTreeSet::new(),
            members: Vec::new(),
        };
        cluster.admit(member);
        cluster
    }

    fn admit(&mut self, member: Member) {
        self.names.insert(folded(&member.name));
        if let Some(name) = member.repository.as_deref().and_then(repository_name) {
            self.names.insert(name);
        }
        self.members.push(member);
    }

    fn has_room_for(&self, member: &Member) -> bool {
        !self
            .members
            .iter()
            .any(|known| known.host == member.host && folder(&known.path) != folder(&member.path))
    }

    fn key(&self) -> GroupKey {
        match &self.identity {
            Identity::Repository { remote, .. } => GroupKey(format!("repository:{remote}")),
            Identity::Folder { .. } => {
                let first = &self.members[0];
                GroupKey::folder(&first.host, &first.project)
            }
        }
    }

    fn named(&self, label: String) -> Group {
        Group {
            key: self.key(),
            label,
            remote: matches!(self.identity, Identity::Repository { .. }),
        }
    }

    fn label(&self) -> String {
        match &self.identity {
            Identity::Repository { url, .. } => super::list::qualified_label(url),
            Identity::Folder { name, .. } => name.clone(),
        }
    }

    fn full_label(&self) -> String {
        match &self.identity {
            Identity::Repository { url, .. } => without_scheme(url).to_owned(),
            Identity::Folder { name, path } => {
                parent(path).map_or_else(|| name.clone(), |parent| format!("{parent}/{name}"))
            }
        }
    }
}

#[must_use]
pub fn groups(mut members: Vec<Member>) -> BTreeMap<(HostId, ProjectId), Group> {
    members.sort_by_cached_key(|member| {
        (
            member.repository.is_none(),
            member.repository.as_deref().map(remote_key),
            folded(&member.name),
            member.clone(),
        )
    });
    members.dedup();
    let mut clusters: Vec<Cluster> = Vec::new();
    let mut remotes: HashMap<String, usize> = HashMap::new();
    let mut named: HashMap<String, BTreeSet<usize>> = HashMap::new();
    for member in members {
        let home = member.repository.as_deref().map_or_else(
            || {
                named
                    .get(&folded(&member.name))
                    .into_iter()
                    .flatten()
                    .copied()
                    .find(|cluster| clusters[*cluster].has_room_for(&member))
            },
            |url| remotes.get(&remote_key(url)).copied(),
        );
        let cluster = if let Some(cluster) = home {
            clusters[cluster].admit(member);
            cluster
        } else {
            clusters.push(Cluster::of(member));
            clusters.len() - 1
        };
        if let Identity::Repository { remote, .. } = &clusters[cluster].identity {
            remotes.entry(remote.clone()).or_insert(cluster);
        }
        for name in &clusters[cluster].names {
            if let Some(clusters) = named.get_mut(name) {
                clusters.insert(cluster);
            } else {
                named.insert(name.clone(), BTreeSet::from([cluster]));
            }
        }
    }
    let mut shown: HashMap<String, usize> = HashMap::new();
    for cluster in &clusters {
        *shown.entry(folded(&cluster.label())).or_default() += 1;
    }
    clusters
        .into_iter()
        .flat_map(|cluster| {
            let label = cluster.label();
            let group = cluster.named(if shown[&folded(&label)] > 1 {
                cluster.full_label()
            } else {
                label
            });
            cluster
                .members
                .into_iter()
                .map(move |member| ((member.host, member.project), group.clone()))
        })
        .collect()
}

fn folded(name: &str) -> String {
    name.trim().to_lowercase()
}

fn without_scheme(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.trim_end_matches('/');
    rest.strip_suffix(".git").unwrap_or(rest)
}

fn remote_key(url: &str) -> String {
    folded(without_scheme(url))
}

fn repository_name(url: &str) -> Option<String> {
    without_scheme(url)
        .rsplit_once('/')
        .map(|(_, name)| folded(name))
}

fn folder(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
}

fn parent(path: &str) -> Option<&str> {
    folder(path)
        .rsplit(['/', '\\'])
        .nth(1)
        .filter(|parent| !parent.is_empty())
}

#[derive(Debug)]
pub struct Conversation<'a> {
    pub host: &'a HostData,
    pub id: &'a ProjectId,
    pub group: Group,
    pub label: String,
    pending_peer: bool,
}

fn preparing(host: &HostData) -> bool {
    host.is_live() && host.settings.daemon_board().activation == 0
}

fn ready(host: &HostData, project: &ProjectId, pending_peer: bool) -> bool {
    host.can_open_conversation(&project.conversation())
        && (!pending_peer
            || host
                .settings
                .daemon_board()
                .last_message
                .contains_key(project))
}

#[must_use]
pub fn personal_ready(core: &Core, host: &HostData) -> bool {
    let pending_peer = core
        .hosts()
        .any(|(_, peer)| peer.id != host.id && peer.switch(HostSwitch::Daemon) && preparing(peer));
    ready(host, &ProjectId::scratch(), pending_peer)
}

impl Conversation<'_> {
    #[must_use]
    pub fn ready(&self) -> bool {
        ready(self.host, self.id, self.pending_peer)
    }

    fn priority(&self, core: &Core) -> impl Ord {
        core.conversation_priority(self.host, self.id)
    }
}

pub(crate) fn conversation_groups(core: &Core) -> BTreeMap<(HostId, ProjectId), Group> {
    let members = core
        .hosts()
        .map(|(_, host)| host)
        .filter(|host| host.switch(HostSwitch::Daemon))
        .flat_map(|host| {
            host.projects
                .values()
                .filter(|project| !project.id.is_scratch() && !project.removed)
                .map(|project| Member {
                    host: host.id.clone(),
                    project: project.id.clone(),
                    name: project.name.clone(),
                    path: project.path.clone(),
                    repository: host.repository_url(&project.id).map(str::to_owned),
                })
        })
        .collect();
    groups(members)
}

fn age(project: &artisan_api::Project) -> (artisan_api::Timestamp, ProjectId) {
    (project.created_at, project.id.clone())
}

#[must_use]
pub fn conversations(core: &Core) -> Vec<Conversation<'_>> {
    let mut chosen = BTreeMap::new();
    for ((host, project), group) in conversation_groups(core) {
        let data = core
            .host(&host)
            .expect("invariant: the project host is in the same snapshot");
        let project = data
            .projects
            .get(&project)
            .expect("invariant: the conversation project is in the same snapshot");
        let label = group
            .label
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .expect("invariant: splitting a label yields at least one part")
            .to_owned();
        let mut candidate = Conversation {
            host: data,
            id: &project.id,
            group,
            label,
            pending_peer: false,
        };
        let target = chosen.entry(candidate.group.key.clone());
        match target {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert((candidate, age(project)));
            }
            std::collections::btree_map::Entry::Occupied(mut previous) => {
                let current = &mut previous.get_mut().0;
                if candidate.priority(core) > current.priority(core) {
                    candidate.pending_peer = current.pending_peer || preparing(current.host);
                    previous.insert((candidate, age(project)));
                } else {
                    current.pending_peer |= preparing(candidate.host);
                }
            }
        }
    }
    let mut rows = chosen.into_values().collect::<Vec<_>>();
    rows.sort_by(|(_, left), (_, right)| right.cmp(left));
    rows.into_iter().map(|(row, _)| row).collect()
}
