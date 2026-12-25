use super::*;

fn editor_with(account: &str) -> tempfile::TempDir {
    let data = tempfile::tempdir().expect("create the Editor's data folder");
    std::fs::write(data.path().join("account.json"), account).expect("write the account file");
    data
}

#[test]
fn a_purge_forgets_the_sign_in_the_editor_saved_for_its_own_server() {
    let data = editor_with(r#"{"in_keychain":true,"base_url":"https://core.example"}"#);

    assert_eq!(
        saved_credential(data.path()).expect("read the account file"),
        Some(SessionCredential::of_editor(
            data.path(),
            "https://core.example"
        ))
    );
}

#[test]
fn an_editor_that_never_named_a_server_saved_its_sign_in_for_artisan() {
    for account in [
        r#"{"in_keychain":true}"#,
        r#"{"in_keychain":true,"base_url":" "}"#,
    ] {
        let data = editor_with(account);

        assert_eq!(
            saved_credential(data.path()).expect("read the account file"),
            Some(SessionCredential::of_editor(
                data.path(),
                "https://api.artisan.st"
            )),
            "{account}"
        );
    }
}

#[test]
fn an_editor_that_saved_no_sign_in_leaves_the_credential_store_alone() {
    let signed_out = editor_with(r#"{"base_url":"https://core.example"}"#);
    let never_ran = tempfile::tempdir().expect("create the Editor's data folder");

    assert_eq!(
        saved_credential(signed_out.path()).expect("read the account file"),
        None
    );
    assert_eq!(
        saved_credential(never_ran.path()).expect("a missing account file is no sign-in"),
        None
    );
}
