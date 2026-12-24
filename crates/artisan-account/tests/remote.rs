use artisan_account::RemoteSignIn;
use artisan_account::remote::confirmation_code;

#[test]
fn the_code_matches_what_the_website_derives_from_the_same_challenge() {
    assert_eq!(
        confirmation_code("8O9v0tH5c0n3Yq1mW2xZ4bA6dE7fG8hJ9kL0pQ1rS2t"),
        "208 199"
    );
    assert_eq!(confirmation_code(&"A".repeat(43)), "687 813");
}

#[test]
fn the_link_carries_the_challenge_and_an_escaped_device_name_but_never_the_verifier() {
    let sign_in = RemoteSignIn::from_secret([7; 32]);
    let link = sign_in.link("https://artisan.st/auth/", "Ada's mini & co");

    let (address, query) = link.split_once('?').unwrap();
    assert_eq!(address, "https://artisan.st/auth/device");
    let fields: Vec<_> = query.split('&').collect();
    assert_eq!(fields.len(), 2, "{link}");
    let challenge = fields[0].strip_prefix("challenge=").unwrap();
    assert_eq!(challenge.len(), 43);
    assert_eq!(fields[1], "name=Ada%27s%20mini%20%26%20co");
    assert!(!link.contains(sign_in.verifier()));
    assert_eq!(sign_in.code(), confirmation_code(challenge));
}
