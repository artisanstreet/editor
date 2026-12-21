use editor_aqua::frame::overview::links::Links;

#[test]
fn keeps_the_first_preview_and_review_from_the_reply() {
    let links = Links::from_reply(
        "See [my change](https://github.com/artisanstreet/editor/pull/1224) and <http://localhost:4173/view?q=demo>. Backup http://localhost:8000",
    );
    assert_eq!(
        links.preview.expect("preview").as_str(),
        "http://localhost:4173/view?q=demo"
    );
    assert_eq!(
        links.pull.expect("review").path(),
        "/artisanstreet/editor/pull/1224"
    );
}

#[test]
fn unrelated_urls_and_lookalikes_do_not_get_project_actions() {
    let links = Links::from_reply(
        "https://github.com.example/a/b/pull/1 https://github.com/a/b/issues/1 https://github.com/a/b/pull/new http://localhost.example:3000 http://user@localhost:1234",
    );
    assert!(links.preview.is_none());
    assert!(links.pull.is_none());
}
