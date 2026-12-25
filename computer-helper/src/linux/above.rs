use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Cover {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
}

#[derive(Debug, Deserialize)]
struct Workspace {
    id: i64,
}

#[derive(Debug, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "this is what Hyprland answers"
)]
struct Client {
    address: String,
    mapped: bool,
    hidden: bool,
    at: [i32; 2],
    size: [i32; 2],
    workspace: Workspace,
    floating: bool,
    #[serde(default)]
    pinned: bool,
}

pub(super) fn on_hyprland(clients: &[u8], window: u64) -> Result<Vec<Cover>, serde_json::Error> {
    let clients: Vec<Client> = serde_json::from_slice(clients)?;
    let address = format!("{window:#x}");
    let Some(target) = clients
        .iter()
        .find(|client| client.address == address && !client.floating)
    else {
        return Ok(Vec::new());
    };
    Ok(clients
        .iter()
        .filter(|client| client.floating && client.mapped && !client.hidden)
        .filter(|client| client.pinned || client.workspace.id == target.workspace.id)
        .map(|client| Cover {
            x: client.at[0],
            y: client.at[1],
            width: client.size[0],
            height: client.size[1],
        })
        .collect())
}

#[derive(Debug, Deserialize)]
struct Node {
    id: u64,
    pid: Option<u32>,
    rect: Cover,
    #[serde(default)]
    visible: bool,
    #[serde(default)]
    fullscreen_mode: u8,
    #[serde(default)]
    nodes: Vec<Self>,
    #[serde(default)]
    floating_nodes: Vec<Self>,
}

impl Node {
    fn tiles(&self, window: u64) -> bool {
        (self.id == window && self.fullscreen_mode == 0)
            || self.nodes.iter().any(|node| node.tiles(window))
    }

    fn floats(&self, covers: &mut Vec<Cover>) {
        for node in &self.nodes {
            node.floats(covers);
        }
        for node in &self.floating_nodes {
            node.shown(covers);
        }
    }

    fn shown(&self, covers: &mut Vec<Cover>) {
        if self.pid.is_some() && self.visible {
            covers.push(self.rect);
        }
        for node in self.nodes.iter().chain(&self.floating_nodes) {
            node.shown(covers);
        }
    }
}

pub(super) fn on_sway(tree: &[u8], window: u64) -> Result<Vec<Cover>, serde_json::Error> {
    let root: Node = serde_json::from_slice(tree)?;
    let mut covers = Vec::new();
    if root.tiles(window) {
        root.floats(&mut covers);
    }
    Ok(covers)
}

pub(super) fn on_a_stack(windows: &[platform_linux::x11::WindowInfo], window: u64) -> Vec<Cover> {
    let Some(own) = windows
        .iter()
        .find(|listed| listed.xid == window)
        .and_then(|listed| listed.z_index)
    else {
        return Vec::new();
    };
    windows
        .iter()
        .filter(|listed| listed.is_on_screen && listed.z_index.is_some_and(|other| other > own))
        .filter(|listed| !listed.title.starts_with("Popup of "))
        .map(|listed| Cover {
            x: listed.x,
            y: listed.y,
            width: i32::try_from(listed.width).unwrap_or(i32::MAX),
            height: i32::try_from(listed.height).unwrap_or(i32::MAX),
        })
        .collect()
}
