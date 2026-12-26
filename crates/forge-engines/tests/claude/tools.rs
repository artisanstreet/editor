use super::tools::tool_kind;
use artisan_api::ToolKind;
use serde_json::json;

#[test]
fn replacements_preserve_line_endings_and_context_in_claude_patches() {
    for (old, new) in [
        ("", ""),
        ("α\r\nα\r\nlast", "β\r\nβ\r\n終"),
        ("one\rtwo\r", "three\rfour\r"),
        ("a\nb\nc\n", "c\nd\ne\n"),
        ("y\nx\na\n", "a\nx\n"),
        ("a\nx\n", "y\nz\na\n"),
        ("common\nold\n", "common\nnew"),
        ("same", "same"),
    ] {
        let input = json!({"file_path":"doc", "old_string":old, "new_string":new});
        let ToolKind::Edit { changes } = tool_kind("Edit", &input).unwrap() else {
            panic!("Claude Edit should produce file changes");
        };
        let expected = similar::TextDiff::from_lines(old, new)
            .unified_diff()
            .to_string();
        assert_eq!(
            changes.inline().unwrap()[0].diff,
            Some(expected.into()),
            "replacement {old:?} → {new:?}"
        );
    }
}

#[test]
fn a_multi_edit_keeps_each_patch_in_order_with_its_own_newline_markers() {
    let input = json!({
        "file_path": "doc",
        "edits": [
            {"old_string":"red", "new_string":"blue\n"},
            {"old_string":"a\nb\n", "new_string":"b\nc"}
        ]
    });
    let ToolKind::Edit { changes } = tool_kind("MultiEdit", &input).unwrap() else {
        panic!("Claude MultiEdit should produce file changes");
    };
    let expected = "@@ -1 +1 @@\n-red\n\\ No newline at end of file\n+blue\n\n@@ -1,2 +1,2 @@\n-a\n b\n+c\n\\ No newline at end of file\n";
    assert_eq!(changes.inline().unwrap()[0].diff, Some(expected.into()));
}

fn workflow_name(input: &serde_json::Value) -> Option<String> {
    let kind = tool_kind("Workflow", input).expect("a workflow call is valid");
    let ToolKind::Workflow { name, .. } = kind else {
        panic!("a workflow call decoded as {kind:?}");
    };
    name
}

#[test]
fn a_workflow_is_named_from_its_saved_name_or_its_script_meta() {
    assert_eq!(
        workflow_name(&json!({"name": "nightly-audit"})).as_deref(),
        Some("nightly-audit")
    );
    assert_eq!(
        workflow_name(&json!({
            "script": "export const meta = {\n  name: 'review-changes',\n  description: 'x',\n}"
        }))
        .as_deref(),
        Some("review-changes")
    );
    assert_eq!(
        workflow_name(&json!({"script": "export const meta = { description: \"x\" }"})),
        None
    );
}
