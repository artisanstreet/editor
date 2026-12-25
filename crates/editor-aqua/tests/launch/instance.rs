use super::*;

fn peer(args: &[&str]) -> SecondLaunch {
    #[cfg(target_os = "linux")]
    {
        SecondLaunch::new(
            "/work".into(),
            args.iter().map(OsString::from),
            Some("activation".to_owned()),
        )
    }
    #[cfg(windows)]
    {
        SecondLaunch::from_units(
            Vec::new(),
            args.iter().map(|arg| arg.encode_utf16().collect()),
        )
    }
}

#[test]
fn a_second_launch_exits_only_for_an_accepted_link() {
    let accepted = |_: &AppId, _: Option<OsString>, _: LaunchHandler| Ok(Claim::Done);
    assert!(matches!(claim(None, accepted), Launch::Open(None)));
    assert!(matches!(
        claim(Some("artisan://usage".into()), accepted),
        Launch::Forwarded
    ));
    let result = claim(Some("artisan://usage".into()), |id, _, _| {
        Err(ClaimError::WorkingDirectory {
            #[cfg(target_os = "linux")]
            app_id: id.clone(),
            #[cfg(windows)]
            app_id: id.as_str().into(),
            source: std::io::ErrorKind::NotFound.into(),
        })
    });
    assert!(matches!(result, Launch::Open(None)));
}

#[test]
fn the_conversation_or_settings_link_is_the_only_forwarded_argument() {
    let args = [
        "--unrelated",
        "https://example.org",
        "artisan://settings/invalid",
        "artisan://usage",
        "artisan://computers",
    ];
    let (url, screen) = crate::launch::first_link(args.map(OsString::from)).unwrap();
    assert_eq!(screen, Screen::Usage);
    let result = claim(Some(url), |_, request, _| {
        assert_eq!(request, Some("artisan://usage".into()));
        Ok(Claim::Done)
    });
    assert!(matches!(result, Launch::Forwarded));
}

#[test]
fn the_receiver_revalidates_the_link_and_keeps_the_activation_token() {
    assert!(incoming(peer(&[])).is_none());
    assert!(incoming(peer(&["artisan://usage?token=ignored", "--install"])).is_none());
    let link = incoming(peer(&["artisan://thread/laptop/thread-1"])).unwrap();
    assert_eq!(
        link.screen,
        Screen::from_link("artisan://thread/laptop/thread-1").unwrap()
    );
    #[cfg(target_os = "linux")]
    assert_eq!(link.launch.activation_token(), Some("activation"));
}
