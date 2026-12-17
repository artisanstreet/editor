use super::issues;
use artisan_api::{McpServerOrigin, McpServerProblem};
use serde_json::json;

#[test]
fn only_servers_the_user_can_fix_are_reported_with_where_they_were_set_up() {
    let found: Vec<_> = issues(&json!({
        "mcp_servers": [
            { "name": "artisan", "status": "failed", "source": "dynamic" },
            { "name": "helium", "status": "connected", "source": "dynamic" },
            { "name": "off", "status": "disabled", "source": "user" },
            { "name": "blender", "status": "failed", "source": "dynamic" },
            { "name": "notion", "status": "needs-auth", "source": "user" },
            { "name": "claude.ai Claude Docs", "status": "pending", "source": "claudeai" },
        ]
    }))
    .unwrap()
    .into_iter()
    .map(|issue| (issue.name, issue.origin, issue.problem))
    .collect();
    assert_eq!(
        found,
        [
            (
                "blender".to_owned(),
                McpServerOrigin::Artisan,
                McpServerProblem::Failed
            ),
            (
                "notion".to_owned(),
                McpServerOrigin::Engine,
                McpServerProblem::NeedsSignIn
            ),
            (
                "Claude Docs".to_owned(),
                McpServerOrigin::Connector,
                McpServerProblem::NoAnswer
            ),
        ]
    );
}
