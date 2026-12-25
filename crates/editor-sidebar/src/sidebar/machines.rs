use aqua_ui::element::Element;
use editor_core::{HostData, Outage};
use editor_ui::kit::RowItem;
use editor_ui::theme::ArtisanTheme;

const GREYED: f32 = 0.23;

#[must_use]
pub(super) fn greyed(theme: &ArtisanTheme) -> ArtisanTheme {
    let mut theme = *theme;
    let grey = theme
        .colors
        .text_muted
        .animate_to(theme.colors.frame, GREYED);
    theme.colors.text = grey;
    theme.colors.text_muted = grey;
    theme.colors.link = grey;
    theme.colors.link_gradient = [grey; 2];
    theme
}

#[must_use]
pub fn offline_line(host: &HostData) -> String {
    describe(host, &host.name)
}

#[must_use]
pub fn forge_notice(host: &HostData) -> String {
    describe(host, &format!("Forge on {}", host.name))
}

fn describe(host: &HostData, name: &str) -> String {
    match host.outage() {
        Some(Outage::Unauthorized) => format!("{name} needs pairing again"),
        Some(Outage::Incompatible(_)) => format!("{name} needs an update"),
        Some(
            Outage::WslHung { .. }
            | Outage::WslStopped { .. }
            | Outage::ForgeStopped { .. }
            | Outage::ForgeStalled
            | Outage::OverQuota { .. },
        ) => format!("{name} is unavailable"),
        Some(Outage::MachineRemoved { .. }) => format!("{name} was removed"),
        Some(Outage::MachineOffline { .. }) | None => format!("{name} is offline"),
    }
}

#[must_use]
pub fn offline(host: &HostData) -> bool {
    host.outage().is_some()
}

#[must_use]
pub fn heading_line(theme: &ArtisanTheme, key: String, words: String) -> Element {
    RowItem::new(
        key,
        *theme,
        super::geometry::HEADING,
        super::geometry::LIST,
        words,
    )
    .build()
}
