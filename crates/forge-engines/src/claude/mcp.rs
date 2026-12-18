use super::decoder::DecodeError;
use artisan_api::{McpServerIssue, McpServerOrigin, McpServerProblem};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Report {
    #[serde(default)]
    mcp_servers: Vec<Server>,
}

#[derive(Deserialize)]
struct Server {
    name: String,
    status: Connection,
    #[serde(default)]
    source: Source,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Connection {
    NeedsAuth,
    Failed,
    Pending,
    #[serde(other)]
    Settled,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Dynamic,
    #[default]
    #[serde(other)]
    OutsideArtisan,
}

pub(super) fn issues(frame: &Value) -> Result<Vec<McpServerIssue>, DecodeError> {
    let report = Report::deserialize(frame).map_err(DecodeError::McpServers)?;
    Ok(report
        .mcp_servers
        .into_iter()
        .filter(|server| matches!(server.source, Source::Dynamic))
        .filter(|server| !crate::customise::is_gateway_mcp(&server.name))
        .filter_map(|server| {
            let problem = match server.status {
                Connection::NeedsAuth => McpServerProblem::NeedsSignIn,
                Connection::Failed => McpServerProblem::Failed,
                Connection::Pending => McpServerProblem::NoAnswer,
                Connection::Settled => return None,
            };
            Some(McpServerIssue {
                name: server.name,
                origin: McpServerOrigin::Artisan,
                problem,
            })
        })
        .collect())
}

#[cfg(test)]
#[path = "../../tests/claude/mcp.rs"]
mod tests;
