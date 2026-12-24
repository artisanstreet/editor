use super::{Unfit, judge_token, judge_user};

#[test]
fn root_is_refused_even_when_it_only_acts_as_someone_else() {
    assert!(matches!(judge_user(0, 0), Err(Unfit::Root { .. })));
    assert!(matches!(judge_user(1000, 0), Err(Unfit::Root { .. })));
    assert!(matches!(judge_user(0, 1000), Err(Unfit::Root { .. })));
    assert!(judge_user(1000, 1000).is_ok());
}

#[test]
fn administrators_and_system_are_refused_on_windows() {
    const MEDIUM: u32 = 0x2000;
    const HIGH: u32 = 0x3000;
    const SYSTEM: u32 = 0x4000;
    for integrity in [HIGH, SYSTEM] {
        assert!(matches!(
            judge_token(integrity, "Default"),
            Err(Unfit::Elevated { .. })
        ));
    }
    assert!(judge_token(MEDIUM, "Default").is_ok());
}

#[test]
fn the_sign_in_and_prompt_desktop_is_refused_on_windows() {
    assert!(matches!(
        judge_token(0x2000, "Winlogon"),
        Err(Unfit::AnotherDesktop { .. })
    ));
}
