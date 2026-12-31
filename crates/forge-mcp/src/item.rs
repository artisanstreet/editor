use crate::machines::{Machines, Target};
use crate::remote::{self, ThreadRef};
use crate::tools::{CallToolError, args};
use crate::transcript::{RenderError, SliceError, render_item};
use crate::{ArtisanError, Failure};
use artisan_api::{Item, ItemId, PeerItemPage, PeerItemRequest, ThreadFailure, ThreadId};
use forge_runs::Hub;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, thiserror::Error)]
pub enum ReadItemError {
    #[error("load transcript item {item}")]
    Load {
        item: ItemId,
        #[source]
        source: forge_store::ReadItemError,
    },
    #[error(
        "Item {item} was not found in the requested conversation. For another machine, pass the full artisan://thread/<machine>/<thread> link."
    )]
    Missing { item: ItemId },
    #[error("read item {item}")]
    Render {
        item: ItemId,
        #[source]
        source: RenderError,
    },
    #[error(
        "Offset {offset} is not a UTF-8 boundary in item {item}. Use the returned next_offset."
    )]
    Offset { item: ItemId, offset: u64 },
}

impl ReadItemError {
    #[must_use]
    pub fn wire(&self) -> artisan_api::Failure {
        match self {
            Self::Load { .. } | Self::Render { .. } => artisan_api::Failure::Internal,
            Self::Missing { item } => {
                artisan_api::Failure::Thread(ThreadFailure::ItemNotFound { item: item.clone() })
            }
            Self::Offset { item, offset } => {
                artisan_api::Failure::Thread(ThreadFailure::InvalidItemOffset {
                    item: item.clone(),
                    offset: *offset,
                })
            }
        }
    }

    pub(crate) fn failure(&self) -> Failure {
        match self {
            Self::Load { .. } | Self::Render { .. } => Failure::Broken,
            Self::Missing { .. } | Self::Offset { .. } => Failure::Refused(self.to_string()),
        }
    }
}

pub async fn read(
    hub: &Hub,
    thread: Option<&ThreadId>,
    request: PeerItemRequest,
) -> Result<PeerItemPage, ReadItemError> {
    let item = hub
        .store()
        .item(&request.item)
        .await
        .map_err(|source| ReadItemError::Load {
            item: request.item.clone(),
            source,
        })?;
    page(hub, item, thread, request).await
}

async fn page(
    hub: &Hub,
    item: Option<Item>,
    thread: Option<&ThreadId>,
    request: PeerItemRequest,
) -> Result<PeerItemPage, ReadItemError> {
    let PeerItemRequest {
        item: id,
        offset,
        limit,
        include_output,
    } = request;
    let item = item
        .filter(|item| thread.is_none_or(|owner| owner == &item.thread_id))
        .ok_or_else(|| ReadItemError::Missing { item: id.clone() })?;
    let render = |source| ReadItemError::Render {
        item: id.clone(),
        source,
    };
    let rendered = render_item(hub.store(), &item, include_output)
        .await
        .map_err(render)?;
    let total_bytes = rendered.len();
    let slice = rendered
        .slice(offset, limit.unwrap_or(16000).clamp(1, 64000))
        .await
        .map_err(|error| match error {
            SliceError::Offset { offset } => ReadItemError::Offset {
                item: id.clone(),
                offset,
            },
            SliceError::Render(source) => render(source),
        })?;
    Ok(PeerItemPage {
        thread: item.thread_id,
        item: id,
        offset,
        text: slice.text,
        next_offset: (slice.end < total_bytes).then_some(slice.end),
        total_bytes,
    })
}

#[derive(Deserialize)]
struct Read {
    thread: Option<String>,
    #[serde(flatten)]
    request: PeerItemRequest,
}

pub(crate) async fn call_loaded(
    hub: &Hub,
    item: Item,
    arguments: Value,
) -> Result<Value, ArtisanError> {
    let Read { thread, request } = args(arguments)?;
    let thread = thread.map(|raw| match remote::thread_ref(&raw) {
        ThreadRef::Local(id) => id,
        ThreadRef::OnMachine { .. } => {
            unreachable!("invariant: project access admits only threads on this machine")
        }
    });
    Ok(json!(
        page(hub, Some(item), thread.as_ref(), request).await?
    ))
}

pub(crate) async fn call(
    hub: &Hub,
    machines: &Machines,
    arguments: Value,
) -> Result<Value, ArtisanError> {
    let Read { thread, request } = args(arguments)?;
    let page = match thread.as_deref().map(remote::thread_ref) {
        None => read(hub, None, request).await?,
        Some(ThreadRef::Local(id)) => read(hub, Some(&id), request).await?,
        Some(ThreadRef::OnMachine { machine, thread }) => {
            match remote::resolve(hub, machines, &machine).await? {
                Target::Here => read(hub, Some(&thread), request).await?,
                Target::There(machine) => {
                    let page: PeerItemPage = machines
                        .call(
                            &machine,
                            "POST",
                            &format!("/threads/{thread}/read-item"),
                            Some(json!(request)),
                        )
                        .await
                        .map_err(CallToolError::from)?;
                    let mut result = json!(page);
                    result["thread"] =
                        Value::String(remote::thread_link(&machine.id, &page.thread));
                    return Ok(result);
                }
            }
        }
    };
    Ok(json!(page))
}
