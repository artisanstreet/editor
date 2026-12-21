use crate::core::{Screen, SettingsPage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Views,
    Overlays,
    Components,
}

impl Tab {
    pub(crate) const ALL: [Self; 3] = [Self::Views, Self::Overlays, Self::Components];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Views => "Views",
            Self::Overlays => "Overlays",
            Self::Components => "Components",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Mounted,
    Reachable,
    Pending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenTarget {
    Home,
    Thread,
    NewThread,
    Marketplace,
    Computers,
    Usage,
    Settings(SettingsPage),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Screen(ScreenTarget),
    Live,
    Palette,
    ModelPicker,
    ProjectPicker,
    Inspector,
    Overview,
    Component(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub detail: &'static str,
    pub tab: Tab,
    pub target: Target,
    pub coverage: Coverage,
}

impl Entry {
    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let query = query.to_ascii_lowercase();
        [self.label, self.group, self.detail, self.id]
            .into_iter()
            .any(|field| field.to_ascii_lowercase().contains(&query))
    }
}

fn settings_entries() -> impl Iterator<Item = Entry> {
    use crate::core::{
        SettingsPage::{Engine, Section},
        SettingsSection,
    };
    use artisan_api::EngineId;

    [
        ("settings-general", SettingsPage::General),
        ("settings-appearance", Section(SettingsSection::Appearance)),
        ("settings-streaming", Section(SettingsSection::Streaming)),
        (
            "settings-model-options",
            Section(SettingsSection::ModelOptions),
        ),
        (
            "settings-notifications",
            Section(SettingsSection::Notifications),
        ),
        (
            "settings-performance",
            Section(SettingsSection::Performance),
        ),
        ("settings-threads", SettingsPage::Threads),
        ("settings-automation", Section(SettingsSection::Automation)),
        ("settings-assistance", Section(SettingsSection::Assistance)),
        ("settings-archive", Section(SettingsSection::Archive)),
        ("settings-global-prompt", SettingsPage::GlobalPrompt),
        ("settings-memory", SettingsPage::Memory),
        ("settings-extensions", SettingsPage::Extensions),
        ("settings-mcps", Section(SettingsSection::McpServers)),
        ("settings-skills", Section(SettingsSection::Skills)),
        ("settings-browser", Section(SettingsSection::Browser)),
        ("settings-account", SettingsPage::Account),
        ("settings-hosts", SettingsPage::Hosts),
        ("settings-about", SettingsPage::About),
        ("settings-claude", Engine(EngineId::Claude)),
        ("settings-codex", Engine(EngineId::Codex)),
        ("settings-opencode", Engine(EngineId::OpenCode)),
        ("settings-antigravity", Engine(EngineId::Antigravity)),
    ]
    .into_iter()
    .map(|(id, page)| Entry {
        id,
        label: page.label(),
        group: "Settings",
        detail: page.label(),
        tab: Tab::Views,
        target: Target::Screen(ScreenTarget::Settings(page)),
        coverage: Coverage::Mounted,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "one flat inventory of every gallery entry"
)]
fn entries() -> Vec<Entry> {
    let mut all = vec![
        Entry {
            id: "view-signed-out",
            label: "Signed out",
            group: "Entry",
            detail: "The sign-in card shown when no account is signed in",
            tab: Tab::Views,
            target: Target::Live,
            coverage: Coverage::Reachable,
        },
        Entry {
            id: "view-home",
            label: "Home",
            group: "Workspace",
            detail: "Forge chooser and connection landing",
            tab: Tab::Views,
            target: Target::Screen(ScreenTarget::Home),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "view-thread",
            label: "Thread",
            group: "Workspace",
            detail: "Open conversation, transcript and composer",
            tab: Tab::Views,
            target: Target::Screen(ScreenTarget::Thread),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "view-new-thread",
            label: "New thread",
            group: "Workspace",
            detail: "Empty conversation with the composer centered",
            tab: Tab::Views,
            target: Target::Screen(ScreenTarget::NewThread),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "view-marketplace",
            label: "Marketplace",
            group: "Workspace",
            detail: "Skills and extensions storefront",
            tab: Tab::Views,
            target: Target::Screen(ScreenTarget::Marketplace),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "view-computers",
            label: "Computers",
            group: "Workspace",
            detail: "Paired computers and remote desktop",
            tab: Tab::Views,
            target: Target::Screen(ScreenTarget::Computers),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "view-usage",
            label: "Usage",
            group: "Workspace",
            detail: "Limits, spend and engine usage",
            tab: Tab::Views,
            target: Target::Screen(ScreenTarget::Usage),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "overlay-palette",
            label: "Command palette",
            group: "Navigation",
            detail: "Search every project and thread",
            tab: Tab::Overlays,
            target: Target::Palette,
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "overlay-inspector",
            label: "Inspector",
            group: "Side panel",
            detail: "The thread inspector beside the transcript",
            tab: Tab::Overlays,
            target: Target::Inspector,
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "overlay-overview",
            label: "Thread overview",
            group: "Side panel",
            detail: "Context, goal and run summary card",
            tab: Tab::Overlays,
            target: Target::Overview,
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "overlay-model-picker",
            label: "Model picker",
            group: "Composer",
            detail: "Engine, model, effort and speed selection",
            tab: Tab::Overlays,
            target: Target::ModelPicker,
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "overlay-project-picker",
            label: "Project picker",
            group: "Composer",
            detail: "Choose the project a new thread belongs to",
            tab: Tab::Overlays,
            target: Target::ProjectPicker,
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "design-text-roles",
            label: "Text roles",
            group: "Design Components",
            detail: "Caption, label, title, prose, code and heading",
            tab: Tab::Components,
            target: Target::Component("design-text-roles"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "design-buttons",
            label: "Buttons",
            group: "Design Components",
            detail: "Primary, special, neutral and quiet tones",
            tab: Tab::Components,
            target: Target::Component("design-buttons"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "design-surfaces",
            label: "Surfaces",
            group: "Design Components",
            detail: "Menu, card, inset, field, bubble and callout",
            tab: Tab::Components,
            target: Target::Component("design-surfaces"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "design-switch",
            label: "Switch",
            group: "Design Components",
            detail: "On and off toggle with a label",
            tab: Tab::Components,
            target: Target::Component("design-switch"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "design-segmented",
            label: "Segmented control",
            group: "Design Components",
            detail: "Smooth and Swift streaming choice",
            tab: Tab::Components,
            target: Target::Component("design-segmented"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "design-trigger",
            label: "Trigger",
            group: "Design Components",
            detail: "Label with a detail line and open state",
            tab: Tab::Components,
            target: Target::Component("design-trigger"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "design-key",
            label: "Key cap",
            group: "Design Components",
            detail: "Keyboard key with content or glyph face",
            tab: Tab::Components,
            target: Target::Component("design-key"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "design-link",
            label: "Link",
            group: "Design Components",
            detail: "Inline link and breadcrumb tones",
            tab: Tab::Components,
            target: Target::Component("design-link"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "content-inline-code",
            label: "Inline code text",
            group: "Components",
            detail: "Markdown inline marks rendered as text spans",
            tab: Tab::Components,
            target: Target::Component("content-inline-code"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "content-chat-bubble",
            label: "Message bubble",
            group: "Components",
            detail: "A user or assistant message in the transcript",
            tab: Tab::Components,
            target: Target::Component("content-chat-bubble"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "content-shimmer",
            label: "Shimmer text",
            group: "Components",
            detail: "Compare Glint with five other status animations.",
            tab: Tab::Components,
            target: Target::Component("content-shimmer"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "content-progress",
            label: "Progress and quota bars",
            group: "Components",
            detail: "Context and engine quota meters",
            tab: Tab::Components,
            target: Target::Component("content-progress"),
            coverage: Coverage::Mounted,
        },
        Entry {
            id: "content-markdown-prose",
            label: "Markdown prose",
            group: "Components",
            detail: "Paragraphs, headings, lists and inline marks",
            tab: Tab::Components,
            target: Target::Component("content-markdown-prose"),
            coverage: Coverage::Pending,
        },
        Entry {
            id: "content-message",
            label: "Message bubble",
            group: "Components",
            detail: "A user or assistant message in the transcript",
            tab: Tab::Components,
            target: Target::Component("content-message"),
            coverage: Coverage::Pending,
        },
        Entry {
            id: "content-code-block",
            label: "Code block",
            group: "Components",
            detail: "Highlighted fence with copy affordance",
            tab: Tab::Components,
            target: Target::Component("content-code-block"),
            coverage: Coverage::Pending,
        },
        Entry {
            id: "content-chart",
            label: "Chart",
            group: "Components",
            detail: "Rich chart views embedded in a reply",
            tab: Tab::Components,
            target: Target::Component("content-chart"),
            coverage: Coverage::Pending,
        },
        Entry {
            id: "content-image",
            label: "Image block",
            group: "Components",
            detail: "Single image and gallery layouts",
            tab: Tab::Components,
            target: Target::Component("content-image"),
            coverage: Coverage::Pending,
        },
        Entry {
            id: "content-composer",
            label: "Composer pieces",
            group: "Components",
            detail: "Draft card, goal strip, attachments and pickers",
            tab: Tab::Components,
            target: Target::Component("content-composer"),
            coverage: Coverage::Pending,
        },
        Entry {
            id: "content-inspector-row",
            label: "Inspector rows",
            group: "Components",
            detail: "Token, cost and context rows from the inspector",
            tab: Tab::Components,
            target: Target::Component("content-inspector-row"),
            coverage: Coverage::Pending,
        },
    ];
    all.extend(settings_entries());
    all
}

pub(crate) fn find(id: &str) -> Option<Entry> {
    entries().into_iter().find(|entry| entry.id == id)
}

pub fn of_tab(tab: Tab, query: &str) -> Vec<Entry> {
    entries()
        .into_iter()
        .filter(|entry| entry.tab == tab && entry.matches(query))
        .collect()
}

pub(crate) fn groups(entries: &[Entry]) -> Vec<(&'static str, Vec<Entry>)> {
    let mut grouped: Vec<(&'static str, Vec<Entry>)> = Vec::new();
    for entry in entries {
        match grouped.iter_mut().find(|(group, _)| *group == entry.group) {
            Some((_, items)) => items.push(*entry),
            None => grouped.push((entry.group, vec![*entry])),
        }
    }
    grouped
}

pub(crate) fn count(tab: Tab, coverage: Coverage) -> usize {
    entries()
        .into_iter()
        .filter(|entry| entry.tab == tab && entry.coverage == coverage)
        .count()
}

pub(crate) fn screen(target: ScreenTarget) -> Screen {
    match target {
        ScreenTarget::Home | ScreenTarget::Thread | ScreenTarget::NewThread => Screen::Home,
        ScreenTarget::Marketplace => Screen::Marketplace,
        ScreenTarget::Computers => Screen::Computers,
        ScreenTarget::Usage => Screen::Usage,
        ScreenTarget::Settings(page) => Screen::Settings(page),
    }
}
