use super::*;
#[test]
fn a_mentioned_thread_reaches_the_engine_by_id_and_the_newest_title_wins() {
    let threads = [
        (ThreadId::from("new"), "Fix sidebar lag".to_owned()),
        (ThreadId::from("old"), "Fix sidebar lag".to_owned()),
    ];
    let text = with_thread_mentions("Like @Fix sidebar lag, twice: @Fix sidebar lag", &threads);
    assert!(
        text.starts_with("Like @Fix sidebar lag, twice: @Fix sidebar lag"),
        "{text}"
    );
    assert!(text.contains("\"Fix sidebar lag\" (`new`)"), "{text}");
    assert_eq!(text.matches("(`new`)").count(), 1, "{text}");
    assert!(!text.contains("`old`"), "{text}");
    assert_eq!(with_thread_mentions("mail me@Fix", &threads), "mail me@Fix");
}
