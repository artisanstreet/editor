use super::*;

const REPLY: &str = "# Title\n\nSee [the guide].\n\n- one\n- two\n\n```rust\nfn main() {}\n```\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\n[the guide]: https://guide.example\n\nDone.\n";

fn signed(shape: &ShapedSource) -> Vec<u64> {
    shape.signatures().iter().copied().collect()
}

fn whole(source: &str) -> Vec<u64> {
    signed(&ShapedSource::new(source, None).expect("shaped"))
}

fn changed_leaves(before: &ShapedSource, after: &ShapedSource) -> Vec<usize> {
    before
        .signatures()
        .iter()
        .zip(after.signatures().iter())
        .enumerate()
        .filter(|(_, (before, after))| before != after)
        .map(|(leaf, _)| leaf)
        .collect()
}

#[test]
fn a_body_appended_at_any_split_signs_the_same_leaves_as_one_read_whole() {
    for split in (0..=REPLY.len()).filter(|split| REPLY.is_char_boundary(*split)) {
        let (head, tail) = REPLY.split_at(split);
        let appended = ShapedSource::new(head, None)
            .and_then(|shape| shape.append(tail))
            .expect("appended");
        assert_eq!(signed(&appended), whole(REPLY), "split at byte {split}");
        assert!(appended.reads(REPLY));
    }
}

#[test]
fn a_late_link_definition_changes_only_the_paragraph_that_uses_it() {
    let head = "Plain words.\n\nSee [the guide].\n\nMore words.\n\n";
    let before = ShapedSource::new(head, None).expect("shaped");
    let after = before
        .append("[the guide]: https://guide.example\n")
        .expect("appended");
    assert_eq!(changed_leaves(&before, &after), [1]);
}

#[test]
fn another_table_row_changes_the_previous_last_row_but_keeps_the_closed_code() {
    let head = "```rust\nlet count = 1;\n```\n\n| item | count |\n| --- | ---: |\n| café | 1 |\n";
    let tail = "| tea | 2 |\n";
    let before = ShapedSource::new(head, None).expect("a table after code");
    let after = before.append(tail).expect("another table row");
    assert_eq!(signed(&after), whole(&format!("{head}{tail}")));
    assert_eq!(changed_leaves(&before, &after), [2]);
}

#[test]
fn a_rewritten_body_is_read_again_from_its_start() {
    let shape = ShapedSource::new("First.\n\nSecond.", None).expect("shaped");
    let rewritten = shape.extend("Other.\n\nSecond.", None).expect("extended");
    assert_eq!(signed(&rewritten), whole("Other.\n\nSecond."));
    assert!(rewritten.reads("Other.\n\nSecond."));
    let commanded = shape
        .extend("First.\n\nSecond.", Some("First."))
        .expect("extended");
    assert_ne!(signed(&commanded)[0], signed(&shape)[0]);
}
