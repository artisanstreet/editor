use artisan_api::EngineId;
use editor_aqua::core::{Screen, SettingsPage, SettingsSection};
use editor_aqua::gallery::{GalleryViews, inventory};
use editor_aqua::shell::application::SectionViews;
use editor_aqua::shell::root::RootViews;
use test_support::clock::ManualClock;
use test_support::editor::shell::{Motion, ThreadShell};

fn open() -> ThreadShell {
    let clock = ManualClock::starting_at(1_700_000_000_000);
    ThreadShell::open_at(
        "gallery-host",
        "gallery-thread",
        Motion::Reduced,
        clock.clock(),
    )
}

#[test]
fn the_panel_mounts_and_switches_representative_views() {
    let mut opened = open();
    let window = opened.window("gallery");
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut gallery = GalleryViews::new(RootViews::default(), true);
    let element = gallery
        .build(&mut shell, &mut resources.ui, &window)
        .expect("the gallery wraps the Editor root");
    resources.ui.mount(|_| element).expect("mount the gallery");
    resources.ui.build_frame().expect("lay out the gallery");
    assert!(
        resources.ui.find_debug_selector("gallery-panel").is_some(),
        "the floating gallery selector is mounted"
    );
    for (entry, expected) in [
        ("view-marketplace", Some(Screen::Marketplace)),
        ("view-computers", Some(Screen::Computers)),
        ("view-usage", Some(Screen::Usage)),
        (
            "settings-appearance",
            Some(Screen::Settings(SettingsPage::Section(
                SettingsSection::Appearance,
            ))),
        ),
        (
            "settings-model-options",
            Some(Screen::Settings(SettingsPage::Section(
                SettingsSection::ModelOptions,
            ))),
        ),
        (
            "settings-notifications",
            Some(Screen::Settings(SettingsPage::Section(
                SettingsSection::Notifications,
            ))),
        ),
        (
            "settings-antigravity",
            Some(Screen::Settings(SettingsPage::Engine(
                EngineId::Antigravity,
            ))),
        ),
        ("view-home", None),
    ] {
        assert!(gallery.activate(&mut shell, entry), "{entry} activates");
        match expected {
            Some(expected) => {
                assert_eq!(shell.core.screen(), &expected, "{entry} opens its screen");
            }
            None => assert!(
                matches!(shell.core.screen(), Screen::Home | Screen::NewThread { .. }),
                "{entry} lands on Home or the new-thread page"
            ),
        }
        let element = gallery
            .build(&mut shell, &mut resources.ui, &window)
            .expect("the gallery rebuilds for the new screen");
        resources.ui.refresh(vec![element]).expect("refresh");
        resources.ui.build_frame().expect("lay out");
    }
    assert!(
        resources.ui.find_debug_selector("gallery-panel").is_some(),
        "the selector survives navigation"
    );
}

#[test]
fn overlays_and_the_catalog_reach_real_state() {
    let mut opened = open();
    let window = opened.window("gallery");
    let ThreadShell {
        mut shell,
        mut resources,
        ..
    } = opened;
    let mut gallery = GalleryViews::new(RootViews::default(), true);
    let element = gallery
        .build(&mut shell, &mut resources.ui, &window)
        .expect("the gallery wraps the Editor root");
    resources.ui.mount(|_| element).expect("mount the gallery");
    resources.ui.build_frame().expect("lay out the gallery");
    assert!(gallery.activate(&mut shell, "overlay-palette"));
    assert_eq!(gallery.shown().selected, Some("overlay-palette"));
    assert!(gallery.activate(&mut shell, "overlay-inspector"));
    assert_eq!(gallery.shown().selected, Some("overlay-inspector"));
    assert!(
        gallery.activate(&mut shell, "overlay-model-picker"),
        "the model picker opens on the thread composer"
    );
    assert!(
        gallery.activate(&mut shell, "overlay-project-picker"),
        "the project picker opens on the thread composer"
    );
    assert!(gallery.activate(&mut shell, "design-buttons"));
    assert_eq!(gallery.shown().catalog, Some("design-buttons"));
    let element = gallery
        .build(&mut shell, &mut resources.ui, &window)
        .expect("the catalog builds");
    resources.ui.refresh(vec![element]).expect("refresh");
    resources.ui.build_frame().expect("lay out");
    assert!(
        resources.ui.find_debug_selector("gallery-stage").is_some(),
        "the component catalog is shown"
    );
}

#[test]
fn the_inventory_separates_design_from_content() {
    let components = inventory::of_tab(inventory::Tab::Components, "");
    assert!(
        components
            .iter()
            .any(|entry| entry.group == "Design Components")
    );
    assert!(components.iter().any(|entry| entry.group == "Components"));
    let settings = inventory::of_tab(inventory::Tab::Views, "settings");
    assert!(settings.iter().all(|entry| entry.group == "Settings"));
    assert_eq!(
        inventory::of_tab(inventory::Tab::Views, "no such thing").len(),
        0
    );
}
