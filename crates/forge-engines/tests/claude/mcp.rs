use super::issues;
use artisan_api::{McpServerOrigin, McpServerProblem};
use serde_json::json;

#[test]
fn only_servers_set_up_in_artisan_are_reported() {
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
        [(
            "blender".to_owned(),
            McpServerOrigin::Artisan,
            McpServerProblem::Failed
        )]
    );
}
