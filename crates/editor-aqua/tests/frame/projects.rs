use super::*;

#[test]
fn only_a_pending_title_types_in_by_whole_graphemes() {
    let mut titles = Titles::default();
    let id = ThreadId::new();
    let now = Instant::now();
    let name = "👩‍💻 Fix";
    let visible = |titles: &Titles, now, reduced| {
        let mut text = name.to_owned();
        titles.reveal(&id, &mut text, now, reduced);
        text
    };
    titles.observe(&id, Some(name), now);
    assert_eq!(visible(&titles, now, false), name);
    titles.observe(&id, None, now);
    titles.observe(&id, Some(name), now);
    assert_eq!(visible(&titles, now, false), "👩‍💻");
    assert_eq!(visible(&titles, now, true), name);
    let halfway = now + std::time::Duration::from_millis(250);
    titles.observe(&id, Some(name), halfway);
    assert_eq!(visible(&titles, halfway, false), "👩‍💻 F");
    assert_eq!(
        titles.typing(halfway, false).get(&id),
        Some(&Typing {
            title: name.to_owned(),
            shown: "👩‍💻 F".to_owned()
        })
    );
    assert!(titles.typing(halfway, true).is_empty());
    titles.advance(now + std::time::Duration::from_millis(500), false);
    assert_eq!(visible(&titles, now, false), name);
}
