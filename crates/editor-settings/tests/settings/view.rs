use editor_core::Browser;
use editor_settings::view::{offered_browsers, relay_bytes};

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

#[test]
fn relay_amounts_read_in_the_largest_whole_unit() {
    const GIB: u64 = 1024 * 1024 * 1024;
    assert_eq!(relay_bytes(1536 * 1024 * 1024), "1.5 GB");
    assert_eq!(relay_bytes(1024 * GIB), "1.0 TB");
    assert_eq!(relay_bytes(100 * 1024 * GIB), "100.0 TB");
}
