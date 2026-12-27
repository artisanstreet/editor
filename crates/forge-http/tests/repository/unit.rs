use super::{
    AvatarError, host_kind, next_redirect, public_https_destination, valid_owner, web_url,
};

#[test]
fn remotes_become_their_browser_pages() {
    assert_eq!(
        web_url("git@github.com:artisanstreet/editor.git").as_deref(),
        Some("https://github.com/artisanstreet/editor")
    );
    assert_eq!(
        web_url("https://github.com/sandersonstabo/shooter").as_deref(),
        Some("https://github.com/sandersonstabo/shooter")
    );
    assert_eq!(
        web_url("ssh://git@gitlab.com:2222/group/sub/repo.git").as_deref(),
        Some("https://gitlab.com/group/sub/repo")
    );
    assert_eq!(
        web_url("git@GitHub.COM:ProjectOwner/Repo.git").as_deref(),
        Some("https://github.com/ProjectOwner/Repo")
    );
    assert_eq!(
        web_url("https://GitLab.com/Group/Project.git").as_deref(),
        Some("https://gitlab.com/Group/Project")
    );
    assert_eq!(web_url("/srv/git/repo.git"), None);
    assert_eq!(web_url("C:\\repos\\thing"), None);
    assert_eq!(host_kind("https://github.com/o/r"), "github");
    assert_eq!(host_kind("https://git.example.com/o/r"), "other");
}

#[test]
fn avatar_destinations_require_public_https_and_safe_owners() {
    let allowed = |raw: &str| public_https_destination(&url::Url::parse(raw).unwrap());
    assert!(allowed("https://github.com/artisanstreet/editor"));
    assert!(allowed("https://1.1.1.1/avatar.png"));
    assert!(!allowed("http://github.com/artisanstreet/editor"));
    assert!(!allowed("https://localhost/api/v4/projects/1"));
    assert!(!allowed("https://gitlab.localhost/api/v4/projects/1"));
    assert!(!allowed("https://127.0.0.1/api/v4/projects/1"));
    assert!(!allowed("https://169.254.169.254/latest/meta-data/"));
    assert!(!allowed("https://10.0.0.1/api/v1/repos/a/b"));
    assert!(!allowed("https://[::1]/api/v4/projects/1"));
    assert!(!allowed("https://[::ffff:127.0.0.1]/api/v4/projects/1"));

    assert!(valid_owner("artisanstreet"));
    assert!(valid_owner("user-name_1.2"));
    assert!(!valid_owner(""));
    assert!(!valid_owner("."));
    assert!(!valid_owner(".."));
    assert!(!valid_owner("owner?query=1"));
    assert!(!valid_owner("owner#frag"));
    assert!(!valid_owner("a/b"));

    let base = url::Url::parse("https://gitlab.example.com/api/v4/projects/a%2Fb").unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::LOCATION,
        reqwest::header::HeaderValue::from_static("http://127.0.0.1:8080/secret"),
    );
    assert!(matches!(
        next_redirect(&base, &headers),
        Err(AvatarError::NotPublic { .. })
    ));
}
