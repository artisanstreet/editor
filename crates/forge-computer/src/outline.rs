use crate::screen::Area;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};

const TEXT_LIMIT: usize = 400;

#[derive(Clone, Copy, Debug, Deserialize)]
struct RawArea {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl From<RawArea> for Area {
    fn from(raw: RawArea) -> Self {
        Self {
            x: raw.x,
            y: raw.y,
            width: raw.w,
            height: raw.h,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawElement {
    element_index: u64,
    role: String,
    element_token: Option<String>,
    automation_id: Option<String>,
    label: Option<String>,
    placeholder: Option<String>,
    value: Option<String>,
    enabled: Option<bool>,
    selected: Option<bool>,
    is_password: Option<bool>,
    #[serde(default)]
    actions: Vec<String>,
    in_web_content: Option<bool>,
    parent_index: Option<u64>,
    screenshot_frame: Option<RawArea>,
    frame: Option<RawArea>,
}

#[derive(Debug, Deserialize)]
struct RawText {
    role: String,
    label: Option<String>,
    value: Option<String>,
    parent_index: Option<u64>,
    frame: Option<RawArea>,
    screenshot_frame: Option<RawArea>,
    enabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RawWindow {
    #[serde(default)]
    elements: Vec<RawElement>,
    #[serde(default)]
    observations: Vec<RawText>,
    elements_complete: Option<bool>,
    truncated: Option<bool>,
    truncation_reason: Option<String>,
    degraded: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Ref(u32);

impl std::fmt::Display for Ref {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "e{}", self.0)
    }
}

impl std::str::FromStr for Ref {
    type Err = NotARef;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .strip_prefix('e')
            .and_then(|digits| digits.parse().ok())
            .map(Self)
            .ok_or_else(|| NotARef(text.to_owned()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} isn't a ref. Refs look like e12 and come from look.")]
pub(crate) struct NotARef(String);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Content {
    Hidden,
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Element {
    pub(crate) token: String,
    pub(crate) role: String,
    pub(crate) name: Option<String>,
    pub(crate) content: Option<Content>,
    pub(crate) enabled: bool,
    pub(crate) web: bool,
    pub(crate) pressable: bool,
    pub(crate) scroller: Option<String>,
    pub(crate) area: Option<Area>,
}

impl Element {
    pub(crate) fn describe(&self) -> String {
        match &self.name {
            Some(name) => format!("{} {}", self.role, quoted(name)),
            None => self.role.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Line {
    of: Option<Ref>,
    depth: usize,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Identity {
    role: String,
    key: String,
    within: String,
    ordinal: usize,
    alike: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coverage {
    Whole,
    OutOfTime,
    Partial,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Places {
    Known,
    Withheld,
}

#[derive(Clone, Debug)]
pub(crate) struct Outline {
    elements: BTreeMap<Ref, Element>,
    lines: Vec<Line>,
    coverage: Coverage,
    places: Places,
}

#[derive(Debug, Default)]
pub(crate) struct Refs {
    known: HashMap<Identity, Ref>,
    last: u32,
}

fn quoted(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut cut: String = flat.chars().take(TEXT_LIMIT).collect();
    if cut.len() < flat.len() {
        cut.push('…');
    }
    format!("\"{}\"", cut.replace('"', "'"))
}

fn plain(role: &str) -> String {
    let bare = role.strip_prefix("AX").unwrap_or(role);
    let mut words = String::with_capacity(bare.len() + 4);
    let mut lower = false;
    for letter in bare.chars() {
        if letter.is_uppercase() && lower {
            words.push(' ');
        }
        lower = letter.is_lowercase();
        words.extend(letter.to_lowercase());
    }
    words.replace('_', " ")
}

fn structural(role: &str) -> bool {
    matches!(
        role,
        "group"
            | "pane"
            | "panel"
            | "custom"
            | "unknown"
            | "filler"
            | "section"
            | "split group"
            | "layout area"
            | "layout item"
            | "scroll area"
            | "scroll pane"
            | "viewport"
            | "generic"
            | "static"
    )
}

fn usable_by_hand(role: &str) -> bool {
    matches!(
        role,
        "checkbox"
            | "check box"
            | "radio button"
            | "combo box"
            | "menu item"
            | "toggle button"
            | "switch"
            | "slider"
            | "link"
            | "page tab"
            | "button"
            | "push button"
            | "list item"
            | "option"
    )
}

fn filled(text: Option<String>) -> Option<String> {
    text.map(|text| {
        text.chars()
            .filter(|letter| !matches!(letter, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{fffc}'))
            .collect::<String>()
            .trim()
            .to_owned()
    })
    .filter(|text| !text.is_empty())
}

enum Node {
    Element {
        parent: Option<usize>,
        area: Option<Area>,
        key: String,
        selected: bool,
        element: Element,
    },
    Text {
        parent: Option<usize>,
        area: Option<Area>,
        words: String,
        text: String,
    },
}

impl Node {
    const fn parent(&self) -> Option<usize> {
        match self {
            Self::Element { parent, .. } | Self::Text { parent, .. } => *parent,
        }
    }

    const fn placed_by_sight(&self) -> bool {
        match self {
            Self::Element { element, .. } => element.token.is_empty(),
            Self::Text { .. } => true,
        }
    }

    const fn area(&self) -> Option<Area> {
        match self {
            Self::Element { area, .. } | Self::Text { area, .. } => *area,
        }
    }
}

fn labelled_by_its_text(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "push button"
            | "toggle button"
            | "check box"
            | "radio button"
            | "link"
            | "list item"
            | "menu item"
            | "tree item"
            | "data item"
            | "page tab"
            | "tab item"
            | "table cell"
            | "cell"
    )
}

fn name_from_text(nodes: Vec<Node>) -> Vec<Node> {
    let mut words: HashMap<usize, String> = HashMap::new();
    for node in &nodes {
        if let Node::Text {
            parent: Some(parent),
            words: found,
            ..
        } = node
        {
            words.entry(*parent).or_insert_with(|| found.clone());
        }
    }
    let nodes: Vec<Node> = nodes
        .into_iter()
        .enumerate()
        .map(|(position, node)| match node {
            Node::Element {
                parent,
                area,
                key,
                selected,
                element,
            } if element.name.is_none()
                && element.content.is_none()
                && labelled_by_its_text(&element.role) =>
            {
                let name = words.remove(&position);
                Node::Element {
                    parent,
                    area,
                    key: if key.is_empty() {
                        name.clone().unwrap_or_default()
                    } else {
                        key
                    },
                    selected,
                    element: Element { name, ..element },
                }
            }
            Node::Element { .. } | Node::Text { .. } => node,
        })
        .collect();
    let names: HashMap<usize, String> = nodes
        .iter()
        .enumerate()
        .filter_map(|(position, node)| match node {
            Node::Element { element, .. } => element.name.clone().map(|name| (position, name)),
            Node::Text { .. } => None,
        })
        .collect();
    nodes
        .into_iter()
        .filter(|node| match node {
            Node::Text {
                parent: Some(parent),
                words,
                ..
            } => names.get(parent) != Some(words),
            Node::Text { parent: None, .. } | Node::Element { .. } => true,
        })
        .collect()
}

fn places(nodes: &[Node]) -> Places {
    const SIBLINGS: usize = 3;
    let mut corner = None;
    let mut siblings: HashMap<usize, usize> = HashMap::new();
    for node in nodes {
        let Node::Element {
            parent: Some(parent),
            area: Some(area),
            ..
        } = node
        else {
            continue;
        };
        let at = (area.x.to_bits(), area.y.to_bits());
        if *corner.get_or_insert(at) != at {
            return Places::Known;
        }
        *siblings.entry(*parent).or_default() += 1;
    }
    if siblings.values().any(|count| *count >= SIBLINGS) {
        Places::Withheld
    } else {
        Places::Known
    }
}

fn read_before(first: Area, second: Area) -> bool {
    let row = first.height.min(second.height) * 0.5;
    if (first.centre().y - second.centre().y).abs() <= row {
        first.x < second.x
    } else {
        first.y < second.y
    }
}

fn scrollers(elements: &[RawElement], positions: &HashMap<u64, usize>) -> Vec<Option<String>> {
    let mut scrollers: Vec<Option<String>> = Vec::with_capacity(elements.len());
    for (own, element) in elements.iter().enumerate() {
        let scrolls = element
            .actions
            .iter()
            .any(|action| action.eq_ignore_ascii_case("scroll"));
        let scroller = match &element.element_token {
            Some(token) if scrolls && !token.is_empty() => Some(token.clone()),
            Some(_) | None => element
                .parent_index
                .and_then(|index| positions.get(&index).copied())
                .filter(|parent| *parent < own)
                .and_then(|parent| scrollers[parent].clone()),
        };
        scrollers.push(scroller);
    }
    scrollers
}

fn nodes(raw: RawWindow) -> Vec<Node> {
    let positions: HashMap<u64, usize> = raw
        .elements
        .iter()
        .enumerate()
        .map(|(position, element)| (element.element_index, position))
        .collect();
    let place = |index: Option<u64>, own: usize| {
        index
            .and_then(|index| positions.get(&index).copied())
            .filter(|parent| *parent < own)
    };
    let count = raw.elements.len();
    let scrollers = scrollers(&raw.elements, &positions);
    raw.elements
        .into_iter()
        .zip(scrollers)
        .enumerate()
        .map(|(position, (raw, scroller))| {
            let value = filled(raw.value);
            let label = filled(raw.label).or_else(|| filled(raw.placeholder));
            let id = filled(raw.automation_id);
            let name = label
                .filter(|label| Some(label) != value.as_ref())
                .filter(|label| Some(label) != id.as_ref() || value.is_none());
            let content = if raw.is_password == Some(true) {
                Some(Content::Hidden)
            } else {
                value.map(Content::Text)
            };
            Node::Element {
                parent: place(raw.parent_index, position),
                area: raw.frame.map(Area::from),
                key: id.or_else(|| name.clone()).unwrap_or_default(),
                selected: raw.selected == Some(true),
                element: Element {
                    token: raw.element_token.unwrap_or_default(),
                    role: plain(&raw.role),
                    name,
                    content,
                    enabled: raw.enabled != Some(false),
                    web: raw.in_web_content == Some(true),
                    pressable: raw.actions.iter().any(|action| {
                        matches!(action.to_lowercase().as_str(), "click" | "press" | "toggle")
                    }),
                    scroller,
                    area: raw.screenshot_frame.map(Area::from),
                },
            }
        })
        .chain(raw.observations.into_iter().filter_map(|raw| {
            let role = plain(&raw.role);
            let text = filled(raw.label).or_else(|| filled(raw.value))?;
            if let Some(area) = raw
                .screenshot_frame
                .map(Area::from)
                .filter(|area| area.seen() && usable_by_hand(&role))
            {
                return Some(Node::Element {
                    parent: place(raw.parent_index, count),
                    area: raw.frame.map(Area::from),
                    key: text.clone(),
                    selected: false,
                    element: Element {
                        token: String::new(),
                        role,
                        name: Some(text),
                        content: None,
                        enabled: raw.enabled != Some(false),
                        web: false,
                        pressable: false,
                        scroller: None,
                        area: Some(area),
                    },
                });
            }
            Some(Node::Text {
                parent: place(raw.parent_index, count),
                area: raw.frame.map(Area::from),
                text: if role.contains("text") || role == "label" {
                    format!("text {}", quoted(&text))
                } else {
                    format!("{role} {}", quoted(&text))
                },
                words: text,
            })
        }))
        .collect()
}

fn children(nodes: &[Node]) -> (Vec<usize>, HashMap<usize, Vec<usize>>) {
    let mut roots = Vec::new();
    let mut under: HashMap<usize, Vec<usize>> = HashMap::new();
    for (position, node) in nodes.iter().enumerate() {
        let siblings = match node.parent() {
            Some(parent) => under.entry(parent).or_default(),
            None => &mut roots,
        };
        let at = match (node, node.area()) {
            (node, Some(area)) if node.placed_by_sight() => siblings
                .iter()
                .position(|sibling| {
                    nodes[*sibling]
                        .area()
                        .is_some_and(|other| read_before(area, other))
                })
                .unwrap_or(siblings.len()),
            (_, _) => siblings.len(),
        };
        siblings.insert(at, position);
    }
    (roots, under)
}

fn within(nodes: &[Node], parent: Option<usize>) -> String {
    let mut at = parent;
    while let Some(position) = at {
        let Node::Element {
            parent, element, ..
        } = &nodes[position]
        else {
            unreachable!("invariant: only elements have children in a window outline");
        };
        match (&element.name, parent) {
            (Some(name), Some(_)) => return format!("{} {name}", element.role),
            (Some(_) | None, _) => at = *parent,
        }
    }
    String::new()
}

impl Refs {
    fn assign(&mut self, nodes: &[Node]) -> HashMap<usize, Ref> {
        let mut groups: BTreeMap<(String, String, String), Vec<usize>> = BTreeMap::new();
        for (position, node) in nodes.iter().enumerate() {
            if let Node::Element {
                parent,
                key,
                element,
                ..
            } = node
            {
                groups
                    .entry((element.role.clone(), key.clone(), within(nodes, *parent)))
                    .or_default()
                    .push(position);
            }
        }
        let mut named: Vec<(usize, Identity)> = groups
            .into_iter()
            .flat_map(|((role, key, within), members)| {
                let alike = members.len();
                members
                    .into_iter()
                    .enumerate()
                    .map(move |(ordinal, position)| {
                        (
                            position,
                            Identity {
                                role: role.clone(),
                                key: key.clone(),
                                within: within.clone(),
                                ordinal,
                                alike,
                            },
                        )
                    })
            })
            .collect();
        named.sort_unstable_by_key(|(position, _)| *position);
        named
            .into_iter()
            .map(|(position, identity)| {
                let known = *self.known.entry(identity).or_insert_with(|| {
                    self.last = self
                        .last
                        .checked_add(1)
                        .expect("invariant: refs in one window fit in u32");
                    Ref(self.last)
                });
                (position, known)
            })
            .collect()
    }
}

struct Writer<'a> {
    nodes: &'a [Node],
    under: &'a HashMap<usize, Vec<usize>>,
    refs: &'a HashMap<usize, Ref>,
    lines: Vec<Line>,
}

fn element_line(element: &Element, selected: bool, id: Ref) -> String {
    let mut text = format!("{} [{id}]", element.describe());
    match &element.content {
        Some(Content::Hidden) => text.push_str(" = (hidden)"),
        Some(Content::Text(value)) => {
            text.push_str(" = ");
            text.push_str(&quoted(value));
        }
        None => {}
    }
    if selected {
        text.push_str(" (selected)");
    }
    if !element.enabled {
        text.push_str(" (disabled)");
    }
    text
}

impl Writer<'_> {
    fn write(&mut self, position: usize, depth: usize) {
        let next = match &self.nodes[position] {
            Node::Text { text, .. } => {
                self.lines.push(Line {
                    of: None,
                    depth,
                    text: text.clone(),
                });
                depth
            }
            Node::Element {
                element, selected, ..
            } => {
                let bare = element.name.is_none() && element.content.is_none();
                if bare && structural(&element.role) {
                    depth
                } else {
                    let id = self.refs[&position];
                    self.lines.push(Line {
                        of: Some(id),
                        depth,
                        text: element_line(element, *selected, id),
                    });
                    depth + 1
                }
            }
        };
        let under = self.under;
        for child in under.get(&position).into_iter().flatten() {
            self.write(*child, next);
        }
    }
}

fn entry_name(name: &str) -> String {
    let shown = name.split('\t').next().unwrap_or(name);
    shown
        .trim()
        .trim_end_matches('…')
        .trim_end_matches("...")
        .trim_end()
        .to_lowercase()
}

fn opens_or_chooses(role: &str) -> bool {
    role.contains("menu")
        || role.contains("button")
        || matches!(role, "list item" | "option" | "tree item" | "data item")
}

impl Outline {
    pub(crate) fn read(raw: RawWindow, refs: &mut Refs) -> Self {
        let coverage = if raw.truncation_reason.as_deref() == Some("timeout") {
            Coverage::OutOfTime
        } else if raw.elements_complete == Some(false)
            || raw.truncated == Some(true)
            || raw.degraded == Some(true)
        {
            Coverage::Partial
        } else {
            Coverage::Whole
        };
        let nodes = name_from_text(nodes(raw));
        let places = places(&nodes);
        let assigned = refs.assign(&nodes);
        let (roots, under) = children(&nodes);
        let mut writer = Writer {
            nodes: &nodes,
            under: &under,
            refs: &assigned,
            lines: Vec::new(),
        };
        for root in roots {
            writer.write(root, 0);
        }
        let lines = writer.lines;
        let elements = nodes
            .into_iter()
            .enumerate()
            .filter_map(|(position, node)| match node {
                Node::Element { element, .. } => Some((
                    assigned[&position],
                    match places {
                        Places::Known => element,
                        Places::Withheld => Element {
                            area: None,
                            ..element
                        },
                    },
                )),
                Node::Text { .. } => None,
            })
            .collect();
        Self {
            elements,
            lines,
            coverage,
            places,
        }
    }

    pub(crate) fn holder(&self, token: &str) -> Option<Ref> {
        self.elements
            .iter()
            .find(|(_, element)| element.token == token)
            .map(|(id, _)| *id)
    }

    pub(crate) fn find(&self, id: Ref) -> Option<&Element> {
        self.elements.get(&id)
    }

    pub(crate) fn entry(&self, name: &str, before: &Self) -> Option<Ref> {
        let wanted = entry_name(name);
        let mut entries: Vec<(bool, Ref)> = self
            .elements
            .iter()
            .filter(|(_, element)| {
                element.enabled
                    && (!element.token.is_empty() || element.area.is_some())
                    && element
                        .name
                        .as_deref()
                        .is_some_and(|name| entry_name(name) == wanted)
            })
            .map(|(id, element)| (before.find(*id).is_some(), *id, element))
            .filter(|(known, _, element)| !known || opens_or_chooses(&element.role))
            .map(|(known, id, _)| (known, id))
            .collect();
        entries.sort_unstable();
        entries.first().map(|(_, id)| *id)
    }

    pub(crate) fn open_list(&self, before: &Self) -> Option<Area> {
        self.elements
            .iter()
            .filter(|(id, element)| {
                before.find(**id).is_none()
                    && matches!(
                        element.role.as_str(),
                        "list" | "list box" | "menu" | "popup menu"
                    )
            })
            .find_map(|(_, element)| element.area)
    }

    pub(crate) fn entries_since(&self, before: &Self) -> Vec<&str> {
        self.elements
            .iter()
            .filter(|(id, element)| before.find(**id).is_none() && opens_or_chooses(&element.role))
            .filter_map(|(_, element)| element.name.as_deref())
            .collect()
    }

    pub(crate) const fn coverage(&self) -> Coverage {
        self.coverage
    }

    pub(crate) const fn places(&self) -> Places {
        self.places
    }

    pub(crate) fn sparse(&self) -> bool {
        self.lines.len() < 3
    }

    pub(crate) fn terminal(&self) -> bool {
        self.elements
            .values()
            .any(|element| element.role == "terminal")
    }

    pub(crate) fn web(&self) -> bool {
        self.elements.values().any(|element| element.web)
    }

    pub(crate) fn mentions(&self, text: &str) -> bool {
        let wanted = text.to_lowercase();
        self.lines
            .iter()
            .any(|line| line.text.to_lowercase().contains(&wanted))
    }

    pub(crate) fn render(&self, query: Option<&str>, limit: usize) -> String {
        let chosen: Vec<&Line> = match query {
            None => self.lines.iter().collect(),
            Some(query) => self.matching(query),
        };
        if chosen.is_empty() {
            return match query {
                Some(query) => format!("Nothing in this window matches {query:?}."),
                None => "This window exposes no readable elements. Work from its picture with coordinates.".to_owned(),
            };
        }
        let left = chosen.len().saturating_sub(limit);
        let mut text = chosen
            .into_iter()
            .take(limit)
            .map(|line| format!("{}{}", "  ".repeat(line.depth), line.text))
            .collect::<Vec<_>>()
            .join("\n");
        if left > 0 {
            text = format!("{text}\n({left} more lines. Narrow with query or raise max_items.)");
        }
        text
    }

    fn matching(&self, query: &str) -> Vec<&Line> {
        let wanted: Vec<String> = query
            .split('|')
            .map(|part| part.trim().to_lowercase())
            .filter(|part| !part.is_empty())
            .collect();
        let mut above: Vec<usize> = Vec::new();
        let mut kept: Vec<usize> = Vec::new();
        for (position, line) in self.lines.iter().enumerate() {
            above.retain(|parent| self.lines[*parent].depth < line.depth);
            let text = line.text.to_lowercase();
            if wanted.iter().any(|part| text.contains(part)) {
                let missing: Vec<usize> = above
                    .iter()
                    .copied()
                    .filter(|parent| !kept.contains(parent))
                    .collect();
                kept.extend(missing);
                kept.push(position);
            }
            above.push(position);
        }
        kept.into_iter()
            .map(|position| &self.lines[position])
            .collect()
    }

    pub(crate) fn changes(&self, before: &Self) -> Vec<String> {
        let old: HashMap<Ref, &str> = before
            .lines
            .iter()
            .filter_map(|line| line.of.map(|id| (id, line.text.as_str())))
            .collect();
        let now: HashSet<Ref> = self.lines.iter().filter_map(|line| line.of).collect();
        let mut words: HashMap<&str, usize> = HashMap::new();
        for line in before.lines.iter().filter(|line| line.of.is_none()) {
            *words.entry(&line.text).or_default() += 1;
        }
        let mut changes = Vec::new();
        for line in &self.lines {
            let sign = match line.of {
                Some(id) => match old.get(&id) {
                    None => "+",
                    Some(text) if *text == line.text => continue,
                    Some(_) => "~",
                },
                None => match words.get_mut(line.text.as_str()) {
                    Some(count) if *count > 0 => {
                        *count -= 1;
                        continue;
                    }
                    Some(_) | None => "+",
                },
            };
            changes.push(format!("{sign} {}", line.text));
        }
        for line in &before.lines {
            let gone = match line.of {
                Some(id) => !now.contains(&id),
                None => words.get_mut(line.text.as_str()).is_some_and(|count| {
                    let left = *count > 0;
                    *count = count.saturating_sub(1);
                    left
                }),
            };
            if gone {
                changes.push(format!("- {}", line.text));
            }
        }
        changes
    }
}

#[cfg(test)]
#[path = "../tests/outline.rs"]
mod tests;
