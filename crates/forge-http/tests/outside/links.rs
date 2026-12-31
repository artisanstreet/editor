use super::*;

#[test]
fn a_thread_link_names_its_computer_and_thread() {
    assert_eq!(
        ThreadLink::parse(" artisan://thread/mch_1/thr-2/ ").unwrap(),
        ThreadLink {
            machine: "mch_1".to_owned(),
            thread: ThreadId::from("thr-2"),
        }
    );
}

#[test]
fn a_link_that_would_reach_another_route_is_refused() {
    for link in [
        "thr-2",
        "artisan://thread/thr-2",
        "artisan://thread//thr-2",
        "artisan://thread/mch_1/",
        "artisan://thread/mch_1/thr-2/cancel",
        "artisan://thread/mch_1/..",
        "artisan://thread/mch_1/thr-2?compact=true",
        "artisan://thread/mch_1/thr%2F2",
    ] {
        let refused = ThreadLink::parse(link).unwrap_err();
        assert!(refused.to_string().contains(link), "{refused}");
    }
}
