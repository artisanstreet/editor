use forge_store::{Store, stored_name};

#[test]
fn an_uploaded_files_name_stays_one_component_every_system_can_store() {
    for (sent, stored) in [
        ("notes.md", "notes.md"),
        ("Årsrapport 2026.pdf", "Årsrapport 2026.pdf"),
        ("../../.ssh/authorized_keys", "authorized_keys"),
        ("C:\\Users\\me\\plan.txt", "plan.txt"),
        ("a:b?.txt", "a_b_.txt"),
        ("con.txt", "_con.txt"),
        ("report. . ", "report"),
        ("..", "file"),
        ("folder/", "file"),
        ("", "file"),
    ] {
        assert_eq!(stored_name(sent), stored, "{sent:?}");
    }
    let long = stored_name(&format!("{}.tar", "ø".repeat(400)));
    assert!(long.len() <= 200 && long.ends_with("ø.tar"), "{long}");
}

#[tokio::test]
async fn files_sharing_a_name_keep_their_own_contents() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let put = |contents: &'static str| store.put_upload("plan.txt".into(), contents.into());
    let first = put("first").await.unwrap();
    let second = put("second").await.unwrap();
    assert_eq!(std::fs::read_to_string(&first.path).unwrap(), "first");
    assert_eq!(std::fs::read_to_string(&second.path).unwrap(), "second");
    assert_eq!(put("first").await.unwrap(), first);
}
