use artisan_api::{
    ItemId, McpAuthStatus, McpServer, McpServerIssue, McpServerOrigin, McpServerProblem, ThreadId,
};
use std::collections::BTreeMap;

pub(crate) fn configured(
    servers: &[McpServer],
    answering: &[McpServer],
    statuses: &BTreeMap<String, McpAuthStatus>,
) -> Vec<McpServerIssue> {
    servers
        .iter()
        .filter_map(|server| {
            let problem = match statuses.get(&server.name) {
                Some(McpAuthStatus::NeedsSignIn) => McpServerProblem::NeedsSignIn,
                Some(McpAuthStatus::NeedsToken) => McpServerProblem::NeedsToken,
                Some(McpAuthStatus::SignedIn) | None => {
                    if answering.iter().any(|known| known.name == server.name) {
                        return None;
                    }
                    McpServerProblem::NoAnswer
                }
            };
            Some(McpServerIssue {
                name: server.name.clone(),
                origin: McpServerOrigin::Artisan,
                problem,
            })
        })
        .collect()
}

pub(crate) fn merged(
    reported: Vec<McpServerIssue>,
    configured: &[McpServerIssue],
) -> Vec<McpServerIssue> {
    let unreported = reported.into_iter().filter(|issue| {
        !configured
            .iter()
            .any(|known| known.origin == issue.origin && known.name == issue.name)
    });
    configured.iter().cloned().chain(unreported).collect()
}

pub(crate) fn notice_id(thread: &ThreadId, issues: &[McpServerIssue]) -> ItemId {
    let mut parts: Vec<_> = issues
        .iter()
        .map(|issue| format!("{:?}:{:?}:{}", issue.origin, issue.problem, issue.name))
        .collect();
    parts.sort_unstable();
    ItemId(format!("mcp-servers:{thread}:{}", parts.join(",")))
}
