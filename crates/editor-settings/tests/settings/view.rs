use editor_core::Browser;
use editor_settings::view::offered_browsers;

fn named(name: &str) -> Browser {
    Browser::Named(name.to_owned())
}

#[test]
fn a_browser_chosen_on_another_computer_stays_offered_beside_the_installed_ones() {
    let installed = ["Firefox".to_owned(), "Helium".to_owned()];
    assert_eq!(
        offered_browsers(&installed, &named("Vivaldi")),
        [
            Browser::SystemDefault,
            named("Firefox"),
            named("Helium"),
            named("Vivaldi"),
        ]
    );
    assert_eq!(
        offered_browsers(&installed, &named("helium")),
        [Browser::SystemDefault, named("Firefox"), named("Helium")]
    );
    assert_eq!(
        offered_browsers(&installed, &Browser::SystemDefault),
        [Browser::SystemDefault, named("Firefox"), named("Helium")]
    );
}
