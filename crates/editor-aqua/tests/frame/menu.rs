use editor_aqua::frame::menu::{Effect, Event, Menu, Spot};

#[test]
fn theme_flips_without_closing_the_menu() {
    let mut menu = Menu::default();
    assert_eq!(
        menu.apply(Event::Pick(Spot::Trigger)),
        Some(Effect::ReadUsage)
    );
    assert!(menu.open());
    assert_eq!(
        menu.apply(Event::Pick(Spot::Theme)),
        Some(Effect::FlipTheme)
    );
    assert!(menu.open());
}

#[test]
fn leaving_actions_close_the_menu_and_report_their_effect() {
    for (spot, effect) in [
        (Spot::Commands, Some(Effect::OpenPalette)),
        (Spot::Settings, Some(Effect::OpenSettings)),
        (Spot::SignOut, Some(Effect::SignOut)),
        (Spot::Identity, Some(Effect::OpenAccount)),
    ] {
        let mut menu = Menu::default();
        menu.apply(Event::Pick(Spot::Trigger));
        assert_eq!(menu.apply(Event::Pick(spot)), effect);
        assert!(!menu.open(), "{spot:?} should close the menu");
    }
}

#[test]
fn opening_and_dismissing_the_account_menu_do_not_animate_the_sidebar() {
    use editor_aqua::frame::sidebar::{Event as SidebarEvent, Sidebar};
    let mut sidebar = Sidebar::default();
    let now = std::time::Instant::now();
    for event in [Event::Pick(Spot::Trigger), Event::Dismissed] {
        (sidebar.emit())(SidebarEvent::Account(event));
        assert!(sidebar.take_events(now, false));
        assert!(!sidebar.tick(now, false));
    }
}
