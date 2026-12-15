#[test]
fn a_wide_tree_includes_the_last_file_in_totals_and_navigation() {
    let mut files = vec![serde_json::json!({"name":"log","value":1}); 5_000];
    files.push(serde_json::json!({"name":"archive","value":1000}));
    let spec = serde_json::json!({"children":files});
    let tree = super::prepare(&spec).unwrap().tree;
    let root = tree.node(0);
    assert!((root.size - 6_000.0).abs() < f64::EPSILON);
    assert_eq!(tree.node(root.children[0]).name, "archive");
}
