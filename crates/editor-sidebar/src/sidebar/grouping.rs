use artisan_api::ProjectId;
use editor_core::HostId;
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

    fn accepts(&self, member: &Member) -> bool {
        match (&self.identity, &member.repository) {
            (Identity::Repository { remote, .. }, Some(url)) => *remote == remote_key(url),
            (Identity::Folder { .. }, Some(_)) => false,
            (Identity::Repository { .. } | Identity::Folder { .. }, None) => {
                self.names.contains(&folded(&member.name))
                    && !self.members.iter().any(|known| {
                        known.host == member.host && folder(&known.path) != folder(&member.path)
                    })
            }
        }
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
    for member in members {
        match clusters.iter_mut().find(|cluster| cluster.accepts(&member)) {
            Some(cluster) => cluster.admit(member),
            None => clusters.push(Cluster::of(member)),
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
            let group = Group {
                key: cluster.key(),
                label: if shown[&folded(&label)] > 1 {
                    cluster.full_label()
                } else {
                    label
                },
            };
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
    pub host: &'a editor_core::HostData,
    pub id: &'a ProjectId,
    pub label: String,
}

impl Conversation<'_> {
    fn priority(&self, core: &editor_core::Core) -> (bool, bool, bool, bool, i64) {
        let id = self.id.conversation();
        let thread = self.host.threads.get(&id);
        let selected = matches!(core.workspace_screen(),editor_core::Screen::Thread{host,thread} if *host==self.host.id && *thread==id);
        (
            selected,
            self.host.is_live() && thread.is_some(),
            self.host.is_waiting(&id),
            self.host.is_working(&id),
            thread.map_or(0, |thread| thread.activity_at),
        )
    }
}

#[must_use]
pub fn conversations(core: &editor_core::Core) -> Vec<Conversation<'_>> {
    let members = core
        .hosts()
        .map(|(_, host)| host)
        .filter(|host| host.switch(editor_core::HostSwitch::Daemon))
        .flat_map(|host| {
            host.projects
                .values()
                .filter(|project| !project.id.is_scratch() && !project.removed)
                .map(|project| Member {
                    host: host.id.clone(),
                    project: project.id.clone(),
                    name: project.name.clone(),
                    path: project.path.clone(),
                    repository: host
                        .repository(&project.id)
                        .and_then(|repo| repo.web_url.clone()),
                })
        })
        .collect();
    let mut chosen = BTreeMap::new();
    for ((host, project), group) in groups(members) {
        let data = core
            .host(&host)
            .expect("invariant: the project host is in the same snapshot");
        let project = data
            .projects
            .get(&project)
            .expect("invariant: the conversation project is in the same snapshot");
        let candidate = Conversation {
            host: data,
            id: &project.id,
            label: group.label,
        };
        let target = chosen.entry(group.key);
        match target {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert((candidate, project.seq));
            }
            std::collections::btree_map::Entry::Occupied(mut previous) => {
                if candidate.priority(core) > previous.get().0.priority(core) {
                    previous.insert((candidate, project.seq));
                }
            }
        }
    }
    let mut rows = chosen.into_values().collect::<Vec<_>>();
    rows.sort_by_key(|(_, seq)| std::cmp::Reverse(*seq));
    rows.into_iter().map(|(row, _)| row).collect()
}
