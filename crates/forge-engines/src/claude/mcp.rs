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
    ClaudeAi,
    #[default]
    #[serde(other)]
    Configured,
}

pub(super) fn issues(frame: &Value) -> Result<Vec<McpServerIssue>, DecodeError> {
    let report = Report::deserialize(frame).map_err(DecodeError::McpServers)?;
    Ok(report
        .mcp_servers
        .into_iter()
        .filter(|server| !crate::customise::is_gateway_mcp(&server.name))
        .filter_map(|server| {
            let problem = match server.status {
                Connection::NeedsAuth => McpServerProblem::NeedsSignIn,
                Connection::Failed => McpServerProblem::Failed,
                Connection::Pending => McpServerProblem::NoAnswer,
                Connection::Settled => return None,
            };
            let (origin, name) = match server.source {
                Source::Dynamic => (McpServerOrigin::Artisan, server.name),
                Source::Configured => (McpServerOrigin::Engine, server.name),
                Source::ClaudeAi => (
                    McpServerOrigin::Connector,
                    server
                        .name
                        .strip_prefix("claude.ai ")
                        .map(str::to_owned)
                        .unwrap_or(server.name),
                ),
            };
            Some(McpServerIssue {
                name,
                origin,
                problem,
            })
        })
        .collect())
}

#[cfg(test)]
#[path = "../../tests/claude/mcp.rs"]
mod tests;
