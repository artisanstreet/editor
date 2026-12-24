use super::*;

const NODE: NodeId = NodeId::from_raw(aqua_core::RawId {
    index: 1,
    generation: 0,
});

const GERMAN: &str = "Der Parser zerlegt den Text in einzelne Wörter und baut daraus einen Baum.";
const ENGLISH: &str = "The parser splits the text into separate words and builds a tree from them.";

fn window(raw: u64) -> AquaWindowId {
    AquaWindowId::new(raw).unwrap()
}

fn announced(languages: &SpokenLanguages, label: &str) -> Option<String> {
    let mut nodes = [SemanticNode {
        label: label.to_owned(),
        language: Some(UNREAD.to_owned()),
        ..SemanticNode::new(NODE, aqua_core::Role::Text)
    }];
    languages.read(window(1), &mut nodes);
    nodes[0].language.clone()
}

#[test]
fn a_paragraph_that_keeps_streaming_is_announced_in_its_latest_language() {
    let languages = SpokenLanguages::default();
    assert_eq!(announced(&languages, "OK"), None);
    assert_eq!(announced(&languages, GERMAN).as_deref(), Some("de"));
    assert_eq!(announced(&languages, ENGLISH).as_deref(), Some("en"));
}

#[test]
fn text_with_a_known_language_keeps_it() {
    let languages = SpokenLanguages::default();
    let mut nodes = [SemanticNode {
        label: GERMAN.to_owned(),
        language: Some("fr".to_owned()),
        ..SemanticNode::new(NODE, aqua_core::Role::Text)
    }];
    languages.read(window(1), &mut nodes);
    assert_eq!(nodes[0].language.as_deref(), Some("fr"));
}

#[test]
fn reading_another_window_keeps_what_the_first_one_knows_until_it_closes() {
    let languages = SpokenLanguages::default();
    let remembered = |id| {
        languages
            .0
            .borrow()
            .get(&window(id))
            .map_or(0, HashMap::len)
    };
    announced(&languages, GERMAN);
    languages.read(window(2), []);
    assert_eq!(remembered(1), 1);
    languages.read(window(1), []);
    assert_eq!(
        remembered(1),
        0,
        "a paragraph that left the window is forgotten"
    );
    announced(&languages, GERMAN);
    languages.close(window(1));
    assert_eq!(remembered(1), 0);
}
