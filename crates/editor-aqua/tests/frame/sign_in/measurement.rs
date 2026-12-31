use super::{Feedback, Page, SignIn, Sizes};
use web_time::Instant;

#[test]
fn entering_cloud_from_an_unmounted_form_never_collapses_the_first_email_field() {
    let mut sign_in = SignIn::default();
    let now = Instant::now();
    sign_in.measure(Sizes::default(), now, false);
    assert_eq!(sign_in.height(now), None);
    let visible = Sizes {
        email_page: 280.0,
        code_page: 176.0,
        ..Sizes::default()
    };
    sign_in.measure(visible, now, false);
    sign_in.measure(Sizes::default(), now, false);
    assert!(!sign_in.animating());
    assert_eq!(sign_in.height(now), None);
    sign_in.present(
        Page::Code,
        false,
        (&Feedback::None, &Feedback::None),
        None,
        now,
        false,
    );
    assert_eq!(sign_in.height(now), Some(visible.email_page));
}
