use super::*;
use std::sync::Arc;

#[test]
fn weak_epochs_keep_evicted_live_leaf_until_explicit_release() {
    let mut epochs = Epochs::default();
    let cached = epochs.issue("a");
    let mounted = Arc::clone(&cached);
    drop(cached);
    epochs.prune();
    assert!(mounted.load(Ordering::Relaxed));
    assert!(epochs.entries.contains_key("a"));
    epochs.release("a");
    assert!(!mounted.load(Ordering::Relaxed));
    let first = epochs.issue("a");
    let replacement = epochs.issue("a");
    assert!(!first.load(Ordering::Relaxed));
    assert!(replacement.load(Ordering::Relaxed));
    let other = epochs.issue("b");
    epochs.clear();
    assert!(!replacement.load(Ordering::Relaxed));
    assert!(!other.load(Ordering::Relaxed));
    let unused = epochs.issue("unused");
    drop(unused);
    epochs.prune();
    assert!(epochs.entries.is_empty());
}

#[test]
fn selected_long_literal_keeps_its_complete_source_after_the_view_is_retired() {
    let text = format!("{}end\n", "界".repeat(750_000));
    let leaf = Arc::new(LiteralLeaf {
        text: Arc::from(text.as_str()),
    });
    assert!(leaf.needs_native_window());
    assert!(leaf.visible_text().ends_with("end"));
    let selected = leaf.selection(SelectionSourceId(3), vec![0], "");
    drop(leaf);
    assert_eq!(selected.source().text.as_ref(), text);
}

#[test]
fn literal_selection_copies_exact_raw_text_while_display_removes_one_newline() {
    let text: Arc<str> = Arc::from("**literal** &amp; 界🙂\n\n");
    let source = selection_source(Arc::clone(&text), SelectionSourceId(7), vec![4, 2], "\n\n");
    assert_eq!(visible_text(&text), "**literal** &amp; 界🙂\n");
    assert_eq!(source.text.as_ref(), text.as_ref());
    let range = 0..visible_text(&text).len();
    let slice = aqua_text::document::SourceSlice {
        source: source.id,
        range: range.clone(),
    };
    assert_eq!(
        crate::ui::text::slice::slice(&source.text, range),
        "**literal** &amp; 界🙂\n"
    );
    assert_eq!(slice.position(slice.range.end).offset, slice.range.end);
    assert_eq!(source.order, [4, 2]);
    assert_eq!(source.separator.as_ref(), "\n\n");
    assert_eq!(
        source.copies,
        <[aqua::prelude::CopySubstitution; 0]>::default()
    );
    assert_eq!(visible_text("no newline"), "no newline");
}
