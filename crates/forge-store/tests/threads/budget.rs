use super::{FIRST_THREAD_RESERVE, STATE_BYTES, read, within};

#[test]
fn pinned_entries_can_fill_the_last_byte_after_skipping_one_that_is_too_large() {
    let first = serde_json::json!({"title": "雪\n\"quoted\""});
    let too_large = serde_json::json!({"title": "abc"});
    let last = serde_json::json!({"title": "ø"});
    let limit = STATE_BYTES - FIRST_THREAD_RESERVE;
    let bytes = read::to_body(&first).unwrap().len() + read::to_body(&last).unwrap().len();
    let mut used = limit - bytes;

    let kept = within(&mut used, limit, vec![&first, &too_large, &last], |_| {
        "a pinned thread".into()
    })
    .unwrap();

    assert_eq!(kept, [&first, &last]);
    assert_eq!(used, limit);
}
