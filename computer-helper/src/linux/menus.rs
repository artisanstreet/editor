use super::places::{Area, area};
use crate::wire::Outcome;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::OnceCell;
use zbus::{Connection, names::OwnedBusName, proxy::CacheProperties, zvariant::OwnedObjectPath};

const PATIENCE: Duration = Duration::from_millis(400);
const NODES: usize = 300;
const WINDOW_NODES: usize = 1500;
const LABELLED_BY: u32 = 2;
const LABEL_LIMIT: i32 = 400;
const DEPTH: usize = 12;
const CHILDREN: usize = 64;
const SHOWING: u32 = 25;
const SENSITIVE: u32 = 24;
const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";

#[derive(Debug, thiserror::Error)]
pub enum MenuError {
    #[error("join the accessibility bus")]
    Join(#[source] zbus::Error),
    #[error("read an open menu")]
    Read(#[source] zbus::Error),
    #[error("read an open menu in time")]
    Slow,
}

static BUS: OnceCell<Connection> = OnceCell::const_new();

async fn join() -> Result<Connection, zbus::Error> {
    let address: String = match std::env::var("AT_SPI_BUS_ADDRESS") {
        Ok(address) if !address.is_empty() => address,
        Ok(_) | Err(_) => Connection::session()
            .await?
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            )
            .await?
            .body()
            .deserialize()?,
    };
    zbus::connection::Builder::address(address.as_str())?
        .build()
        .await
}

#[derive(Clone, Debug)]
struct Node {
    bus: OwnedBusName,
    path: OwnedObjectPath,
}

type Reference = (OwnedBusName, OwnedObjectPath);
type Relation = (u32, Vec<Reference>);

impl Node {
    async fn proxy(&self, interface: &'static str) -> Result<zbus::Proxy<'static>, zbus::Error> {
        zbus::proxy::Builder::new(
            BUS.get()
                .expect("invariant: the bus is joined before nodes"),
        )
        .destination(self.bus.clone())?
        .path(self.path.clone())?
        .interface(interface)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
    }

    async fn children(&self) -> Result<Vec<Self>, zbus::Error> {
        let children: Vec<Reference> = self
            .proxy("org.a11y.atspi.Accessible")
            .await?
            .call("GetChildren", &())
            .await?;
        Ok(children
            .into_iter()
            .map(|(bus, path)| Self { bus, path })
            .collect())
    }

    async fn name(&self) -> Result<String, zbus::Error> {
        self.proxy("org.a11y.atspi.Accessible")
            .await?
            .get_property("Name")
            .await
    }

    async fn label(&self) -> Result<String, zbus::Error> {
        let relations: Vec<Relation> = self
            .proxy("org.a11y.atspi.Accessible")
            .await?
            .call("GetRelationSet", &())
            .await?;
        let label = relations
            .into_iter()
            .find(|(kind, _)| *kind == LABELLED_BY)
            .and_then(|(_, labels)| labels.into_iter().next());
        let Some((bus, path)) = label else {
            return Ok(String::new());
        };
        let label = Self { bus, path };
        let name = label.name().await?;
        if name.is_empty() {
            label
                .proxy("org.a11y.atspi.Text")
                .await?
                .call("GetText", &(0_i32, LABEL_LIMIT))
                .await
        } else {
            Ok(name)
        }
    }

    async fn role(&self) -> Result<String, zbus::Error> {
        self.proxy("org.a11y.atspi.Accessible")
            .await?
            .call("GetRoleName", &())
            .await
    }

    async fn states(&self) -> Result<States, zbus::Error> {
        self.proxy("org.a11y.atspi.Accessible")
            .await?
            .call("GetState", &())
            .await
            .map(States)
    }

    async fn extents(&self) -> Result<Area, zbus::Error> {
        let (x, y, width, height): (i32, i32, i32, i32) = self
            .proxy("org.a11y.atspi.Component")
            .await?
            .call("GetExtents", &(0_u32,))
            .await?;
        Ok(Area {
            x: f64::from(x),
            y: f64::from(y),
            width: f64::from(width),
            height: f64::from(height),
        })
    }
}

struct States(Vec<u32>);

impl States {
    fn holds(&self, state: u32) -> bool {
        self.0
            .get((state / 32) as usize)
            .is_some_and(|word| word & (1 << (state % 32)) != 0)
    }
}

#[derive(Debug)]
pub(super) struct Entry {
    pub(super) name: String,
    pub(super) area: Area,
    pub(super) enabled: bool,
}

async fn entries(popup: Node) -> Result<Vec<Entry>, zbus::Error> {
    let mut entries = Vec::new();
    let mut waiting = vec![(popup, 0)];
    let mut seen = 0;
    while let Some((node, depth)) = waiting.pop() {
        seen += 1;
        if seen > NODES {
            break;
        }
        let role = node.role().await?;
        if role.ends_with("menu item") {
            let (name, states, area) =
                tokio::try_join!(node.name(), node.states(), node.extents())?;
            if !name.is_empty() && states.holds(SHOWING) {
                entries.push(Entry {
                    name,
                    area,
                    enabled: states.holds(SENSITIVE),
                });
            }
        }
        if depth < DEPTH && !role.starts_with("document") {
            let children = node.children().await?;
            waiting.extend(
                children
                    .into_iter()
                    .take(CHILDREN)
                    .rev()
                    .map(|child| (child, depth + 1)),
            );
        }
    }
    Ok(entries)
}

async fn labels(window: Node) -> Result<Vec<String>, zbus::Error> {
    let mut labels = Vec::new();
    let mut waiting = vec![window];
    let mut seen = 0;
    while let Some(node) = waiting.pop() {
        seen += 1;
        if seen > WINDOW_NODES {
            break;
        }
        let role = node.role().await?;
        if role.ends_with("menu item") && node.name().await?.is_empty() {
            labels.push(node.label().await?);
        }
        let holds_content = ["document", "list", "table", "tree"]
            .iter()
            .any(|content| role.starts_with(content));
        if !holds_content {
            waiting.extend(node.children().await?.into_iter().rev());
        }
    }
    Ok(labels)
}

async fn owned_by(node: &Node, process: u32) -> Result<bool, zbus::Error> {
    let owner = zbus::fdo::DBusProxy::new(
        BUS.get()
            .expect("invariant: the bus is joined before nodes"),
    )
    .await?
    .get_connection_unix_process_id(node.bus.as_ref())
    .await;
    match owner {
        Ok(owner) => Ok(owner == process),
        Err(zbus::fdo::Error::NameHasNoOwner(_)) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[derive(Default)]
struct Open {
    window: Option<Area>,
    entries: Vec<Entry>,
    labels: Vec<String>,
}

async fn open(process: u32, title: &str, nameless: bool) -> Result<Open, zbus::Error> {
    let registry = Node {
        bus: REGISTRY
            .try_into()
            .expect("invariant: the registry has a valid name"),
        path: ROOT
            .try_into()
            .expect("invariant: the registry has a valid path"),
    };
    let mut open = Open::default();
    for app in registry.children().await? {
        if !owned_by(&app, process).await? {
            continue;
        }
        for top in app.children().await? {
            let name = top.name().await?;
            if name.is_empty() {
                if top.states().await?.holds(SHOWING) {
                    open.entries.extend(entries(top).await?);
                }
            } else if open.window.is_none() && title.starts_with(&name) {
                open.window = Some(top.extents().await?);
                if nameless {
                    open.labels = labels(top).await?;
                }
            }
        }
    }
    Ok(open)
}

fn is_nameless_entry(row: &Value) -> bool {
    let text = |name| row.get(name).and_then(Value::as_str).unwrap_or_default();
    text("role").ends_with("menu item") && text("label").is_empty()
}

pub(super) fn name_entries(data: &mut Value, labels: Vec<String>) {
    let Some(elements) = data.get_mut("elements").and_then(Value::as_array_mut) else {
        return;
    };
    let nameless: Vec<&mut Value> = elements
        .iter_mut()
        .filter(|row| is_nameless_entry(row))
        .collect();
    if nameless.len() != labels.len() {
        return;
    }
    for (row, label) in nameless.into_iter().zip(labels) {
        if !label.is_empty() {
            row["label"] = Value::String(label);
        }
    }
}

pub(super) fn join_in(data: &mut Value, window: Area, entries: &[Entry]) {
    const FRAME: [&str; 2] = ["w", "h"];
    let rows = |list: &str| {
        data.get(list)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let known = [rows("elements"), rows("observations")].concat();
    let role = |row: &Value| row.get("role").and_then(Value::as_str).map(str::to_owned);
    let label = |row: &Value| row.get("label").and_then(Value::as_str).map(str::to_owned);
    let Some(shown) = known
        .iter()
        .filter(|row| matches!(role(row).as_deref(), Some("frame" | "window" | "dialog")))
        .find_map(|row| area(row.get("frame")?, FRAME))
    else {
        return;
    };
    let scale = shown.width / window.width;
    let missing: Vec<Value> = entries
        .iter()
        .filter(|entry| {
            !known.iter().any(|row| {
                label(row).as_deref() == Some(entry.name.as_str())
                    && role(row).is_some_and(|role| role.ends_with("menu item"))
            })
        })
        .map(|entry| {
            json!({
                "role": "menu item",
                "label": entry.name,
                "enabled": entry.enabled,
                "frame": {
                    "x": (entry.area.x - window.x).mul_add(scale, shown.x),
                    "y": (entry.area.y - window.y).mul_add(scale, shown.y),
                    "w": entry.area.width * scale,
                    "h": entry.area.height * scale,
                },
            })
        })
        .collect();
    let mut observations = rows("observations");
    observations.extend(missing);
    data["observations"] = Value::Array(observations);
}

async fn add(data: &mut Value) -> Result<(), MenuError> {
    let Some(process) = data
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|process| u32::try_from(process).ok())
    else {
        return Ok(());
    };
    let title = data
        .get("window_title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    BUS.get_or_try_init(join).await.map_err(MenuError::Join)?;
    let nameless = data
        .get("elements")
        .and_then(Value::as_array)
        .is_some_and(|elements| elements.iter().any(is_nameless_entry));
    let open = tokio::time::timeout(PATIENCE, open(process, &title, nameless))
        .await
        .map_err(|_elapsed| MenuError::Slow)?
        .map_err(MenuError::Read)?;
    name_entries(data, open.labels);
    if let Some(window) = open.window.filter(|window| window.width >= 1.0)
        && !open.entries.is_empty()
    {
        join_in(data, window, &open.entries);
    }
    Ok(())
}

pub async fn with_open_menus(outcome: Outcome) -> Outcome {
    match outcome {
        Outcome::Done { mut data, picture } => {
            if let Err(error) = add(&mut data).await {
                eprintln!("{}", crate::chain(&error));
            }
            Outcome::Done { data, picture }
        }
        failed @ Outcome::Failed { .. } => failed,
    }
}
