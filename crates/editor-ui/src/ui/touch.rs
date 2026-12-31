use super::preferences::{WHEEL_ZOOM, ZOOMS_ITS_OWN_CONTENT};
use aqua_core::TouchTarget;
pub(crate) const HORIZONTAL_DRAG: &str = "horizontal-drag";
pub(crate) const VOLUME_RAIL: &str = "volume-rail";

pub fn target(ui: &aqua::UiApp, at: aqua_core::Point, default: TouchTarget) -> TouchTarget {
    if default == TouchTarget::Drag {
        return default;
    }
    let tree = ui.tree();
    std::iter::successors(aqua_ui::events::hit_test(tree, at), |node| {
        tree.get(*node).and_then(|record| record.parent)
    })
    .find_map(|node| {
        let record = tree.get(node)?;
        match record.debug_selector.as_deref() {
            Some(ZOOMS_ITS_OWN_CONTENT | WHEEL_ZOOM) => Some(TouchTarget::Transform),
            Some(VOLUME_RAIL) => Some(TouchTarget::Drag),
            Some("sidebar-threads-hover-surface" | HORIZONTAL_DRAG) => {
                Some(TouchTarget::HorizontalDrag)
            }
            _ if record.semantics.role == aqua_core::Role::Slider => {
                Some(TouchTarget::HorizontalDrag)
            }
            _ => None,
        }
    })
    .unwrap_or(default)
}
