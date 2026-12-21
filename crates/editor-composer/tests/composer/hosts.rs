use super::platform_of;
use artisan_api::platform::Platform;
use editor_core::HostKind;

#[test]
fn a_host_shows_the_platform_its_forge_reports_and_falls_back_to_where_it_runs() {
    let wsl = HostKind::Wsl {
        distro: "Ubuntu".into(),
    };
    let account = HostKind::Account {
        account: "account".into(),
        machine: "machine".into(),
    };
    assert_eq!(platform_of(Platform::Unreported, &wsl), Platform::Linux);
    assert_eq!(
        platform_of(Platform::Unreported, &HostKind::Local),
        Platform::current()
    );
    assert_eq!(
        platform_of(Platform::Unreported, &HostKind::Remote),
        Platform::Unreported
    );
    assert_eq!(
        platform_of(Platform::Unreported, &account),
        Platform::Unreported
    );
    assert_eq!(platform_of(Platform::Mac, &HostKind::Remote), Platform::Mac);
    assert_eq!(platform_of(Platform::Windows, &account), Platform::Windows);
}
