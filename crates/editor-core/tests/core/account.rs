use editor_core::{AUTH_ORIGIN, sign_in_destination};

fn return_to(page: &str) -> String {
    let destination = url::Url::parse(&sign_in_destination(
        AUTH_ORIGIN,
        &url::Url::parse(page).expect("test page URL parses"),
    ))
    .expect("sign-in destination parses");
    assert_eq!(
        destination.origin().ascii_serialization(),
        "https://artisan.st",
        "sign-in opens on the site's origin"
    );
    assert_eq!(destination.path(), "/auth", "sign-in opens the auth page");
    destination
        .query_pairs()
        .find_map(|(key, value)| (key == "return_to").then(|| value.into_owned()))
        .expect("sign-in destination carries return_to")
}

#[test]
fn hosted_sign_in_returns_to_the_open_thread_on_the_editor_origin() {
    assert_eq!(
        return_to("https://editor.artisan.st/?thread=01abc&project=7"),
        "https://editor.artisan.st/?thread=01abc&project=7"
    );
}

#[test]
fn a_failed_sign_in_notice_is_not_carried_into_the_next_attempt() {
    assert_eq!(
        return_to("https://editor.artisan.st/?oauth=failed&thread=01abc#section"),
        "https://editor.artisan.st/?thread=01abc"
    );
    assert_eq!(
        return_to("https://editor.artisan.st/?oauth=cancelled"),
        "https://editor.artisan.st/"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[path = "account/approval.rs"]
mod approval;
#[cfg(not(target_arch = "wasm32"))]
#[path = "account/fleet.rs"]
mod fleet;
#[cfg(not(target_arch = "wasm32"))]
#[path = "account/local.rs"]
mod local;
#[cfg(not(target_arch = "wasm32"))]
#[path = "account/passkeys.rs"]
mod passkeys;
#[cfg(not(target_arch = "wasm32"))]
#[path = "account/vault.rs"]
mod vault;
