#[test]
fn a_long_timeline_keeps_the_last_event_in_its_row() {
    let spans: Vec<_> = (0..2_000)
        .map(|start| serde_json::json!({"label":format!("Step {start}"),"start":start,"end":start+3}))
        .collect();
    let layout = super::prepare(&serde_json::json!({"spans":spans})).unwrap();
    let last = layout
        .spans
        .iter()
        .position(|span| span.label == "Step 1999")
        .unwrap();
    assert!(layout.row_spans[layout.spans[last].row].contains(&last));
    assert!(layout.domain.hi >= 2_002.0);
}
