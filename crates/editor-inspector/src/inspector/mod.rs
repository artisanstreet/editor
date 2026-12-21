mod controller;
mod model;
mod owner;
mod view;

pub(crate) use model::entries;
pub use model::{Entry, Fact};

pub use controller::Inspector;

pub(crate) use view::inspector_view;
pub use view::{AgentCard, AgentTarget, InspectorAction, agent_card, render_agent_card};

pub use owner::{BuildInspectorError, InspectorOwner, OwnerAction, SourceIds, SourceTarget};
