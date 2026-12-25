use super::*;
#[test]
fn legacy_inline_text_parses_and_refs_are_never_text() {
    let inline: TextContent = serde_json::from_str("\"a β\"").unwrap();
    assert_eq!(inline.inline(), Some("a β"));
    let reference = TextContent::Stored(ContentRef {
        id: ContentId("a".repeat(64)),
        bytes: 9_000_000,
        lines: 1,
    });
    assert_eq!(reference.inline(), None);
}
