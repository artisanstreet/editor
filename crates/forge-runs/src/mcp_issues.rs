use artisan_api::{
    ItemId, McpAuthStatus, McpServerIssue, McpServerOrigin, McpServerProblem, ThreadId,
};
use std::collections::BTreeMap;

pub(crate) fn configured(
    servers: Vec<String>,
    mut answering: Vec<&str>,
    statuses: &BTreeMap<String, McpAuthStatus>,
) -> Vec<McpServerIssue> {
    let all_answered = servers
        .iter()
        .map(String::as_str)
        .eq(answering.iter().copied());
    if !all_answered {
        answering.sort_unstable();
    }
    servers
        .into_iter()
        .filter_map(|name| {
            let problem = match statuses.get(&name) {
                Some(McpAuthStatus::NeedsSignIn) => McpServerProblem::NeedsSignIn,
                Some(McpAuthStatus::NeedsToken) => McpServerProblem::NeedsToken,
                Some(McpAuthStatus::SignedIn) | None => {
                    if all_answered || answering.binary_search(&name.as_str()).is_ok() {
                        return None;
                    }
                    McpServerProblem::NoAnswer
                }
            };
            Some(McpServerIssue {
                name,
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
