use crate::shell::layout::{self, TITLEBAR_HEIGHT};
use crate::ui::kit::pane::split;
#[cfg(not(any(target_os = "macos", target_arch = "wasm32", target_os = "ios")))]
use crate::ui::kit::{Caption, CaptionButton};
use crate::ui::theme::ArtisanTheme;
use aqua::prelude::{CaptionControl, CaptionRegion, DragRegions, ObservedWindowState};
use aqua_core::Transform2D;
#[cfg(not(any(target_os = "macos", target_arch = "wasm32", target_os = "ios")))]
use aqua_ui::tree::ActivationSource;
use aqua_ui::{
    AlignItems,
    element::{Canvas, Container, Element},
    style::{Length, Style},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

pub(crate) const LEAD: &str = "artisan-titlebar-drag-lead";
pub(crate) const WORDMARK: &str = "artisan-sidebar-wordmark";
const LEFT_DRAG: &str = "artisan-titlebar-left-drag";
const DRAG: &str = "artisan-titlebar-drag";
const METER: &str = "artisan-titlebar-meter";
const MIN: &str = "artisan-desktop-titlebar-minimize";
const MAX: &str = "artisan-desktop-titlebar-maximize";
const CLOSE: &str = "artisan-desktop-titlebar-close";

#[derive(Debug, Clone, Default)]
pub struct Titlebar {
    regions: Rc<RefCell<Option<DragRegions>>>,
    actions: Rc<RefCell<VecDeque<CaptionControl>>>,
    #[cfg(not(any(target_os = "macos", target_arch = "wasm32", target_os = "ios")))]
    hovered: Rc<Cell<Option<CaptionControl>>>,
    changed: Rc<Cell<bool>>,
}

impl Titlebar {
    pub(crate) fn regions(&self) -> Option<DragRegions> {
        self.regions.borrow().clone()
    }

    pub(crate) fn take_actions(&self) -> VecDeque<CaptionControl> {
        std::mem::take(&mut *self.actions.borrow_mut())
    }

    pub(crate) fn take_changed(&self) -> bool {
        self.changed.replace(false)
    }

    pub(crate) fn entry(&self, theme: &ArtisanTheme, window: &ObservedWindowState) -> Element {
        self.with_tools(theme, window, None)
    }

    pub(crate) fn with_tools(
        &self,
        theme: &ArtisanTheme,
        window: &ObservedWindowState,
        tools: Option<Element>,
    ) -> Element {
        let content = Container::row()
            .width(Length::Pct(100.0))
            .height(TITLEBAR_HEIGHT)
            .style(Style::new().flex_shrink(0.0).align(AlignItems::CENTER))
            .children(tools)
            .child(drag(DRAG))
            .children(self.controls(theme, window))
            .build();
        self.measured(content, false, false, TITLEBAR_HEIGHT, window.zoom)
    }

    pub(crate) fn workspace(
        &self,
        theme: &ArtisanTheme,
        window: &ObservedWindowState,
        (header, height): (Vec<Element>, f32),
        meter: Option<Element>,
        inspector_width: Option<f32>,
        centered: bool,
    ) -> Element {
        let meter_right = layout::meter_right(inspector_width);
        let inset = layout::header_right_inset(meter_right, meter.is_some());
        let mut inner = Container::row()
            .height(Length::Pct(100.0))
            .clip(true)
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .min_width(Length::Pct(0.0))
                    .align(AlignItems::CENTER),
            );
        if centered && !header.is_empty() && theme.form == crate::ui::form::Form::Desktop {
            if cfg!(not(any(
                target_os = "macos",
                target_arch = "wasm32",
                target_os = "ios"
            ))) {
                inner = inner.child(
                    Container::new()
                        .width(3.0 * crate::ui::kit::control::caption::WIDTH)
                        .build(),
                );
            }
            inner = inner.child(drag(LEFT_DRAG));
        }
        for child in header {
            inner = inner.child(child);
        }
        inner = inner.child(drag(DRAG)).child(
            Container::new()
                .width(inset)
                .style(Style::new().flex_shrink(0.0))
                .build(),
        );
        let content = Container::row()
            .height(Length::Pct(100.0))
            .clip(true)
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .min_width(Length::Pct(0.0))
                    .align(AlignItems::CENTER),
            )
            .child(inner.build())
            .build();
        let mut root = Container::row()
            .width(Length::Pct(100.0))
            .height(height)
            .style(Style::new().flex_shrink(0.0).align(AlignItems::CENTER))
            .child(content)
            .children(self.controls(theme, window).map(|controls| {
                if height > crate::frame::strip::bar_height(theme) {
                    Container::column()
                        .height(height)
                        .child(
                            Container::row()
                                .height(crate::frame::strip::bar_height(theme))
                                .child(controls)
                                .build(),
                        )
                        .build()
                } else {
                    controls
                }
            }));
        let has_meter = meter.is_some();
        if let Some(meter) = meter {
            root = root.child(
                Container::new()
                    .height(crate::frame::strip::bar_height(theme))
                    .style(
                        Style::new()
                            .absolute_at(None, Some(0.0), Some(meter_right), None)
                            .align(AlignItems::CENTER),
                    )
                    .child(meter)
                    .build()
                    .debug_selector(METER),
            );
        }
        if let Some(width) = inspector_width {
            root = root.child(split(theme).style(Style::new().absolute_at(
                None,
                Some(0.0),
                Some(width - 1.0),
                Some(0.0),
            )));
        }
        self.measured(
            root.build().debug_selector("artisan-desktop-titlebar"),
            true,
            has_meter,
            height,
            window.zoom,
        )
    }

    fn measured(
        &self,
        content: Element,
        lead: bool,
        meter: bool,
        height: f32,
        zoom: f64,
    ) -> Element {
        let regions = Rc::clone(&self.regions);
        let factor = crate::measure::narrow(zoom);
        let native = Container::new()
            .width(Length::Pct(100.0 * factor))
            .height(height)
            .style(
                Style::new()
                    .absolute_at(Some(0.0), Some(0.0), None, None)
                    .transform(Transform2D::scale(1.0 / factor, 1.0 / factor)),
            )
            .child(content)
            .build();
        Canvas::new()
            .width(Length::Pct(100.0))
            .height(pinned_height(height, zoom))
            .style(Style::new().flex_shrink(0.0))
            .on_prepaint(move |tree, _| {
                let bounds = |selector: &str| {
                    let mut nodes = tree.traverse().into_iter().filter(|node| {
                        tree.get(*node).is_some_and(|record| {
                            record.debug_selector.as_deref() == Some(selector)
                        })
                    });
                    let node = nodes.next()?;
                    if nodes.next().is_some() {
                        return None;
                    }
                    let rect = tree.visual_rect(node)?;
                    Some((
                        f64::from(rect.x),
                        f64::from(rect.y),
                        f64::from(rect.w),
                        f64::from(rect.h),
                    ))
                };
                let measured = (|| {
                    let mut result = DragRegions::default();
                    result.draggable.push(bounds(DRAG)?);
                    result.draggable.extend(bounds(LEFT_DRAG));
                    if lead {
                        result.draggable.push(bounds(LEAD)?);
                        result.no_drag.extend(bounds(WORDMARK));
                    }
                    if meter {
                        result.no_drag.push(bounds(METER)?);
                    }
                    for (control, selector) in [
                        (CaptionControl::Minimize, MIN),
                        (CaptionControl::Maximize, MAX),
                        (CaptionControl::Close, CLOSE),
                    ] {
                        result.caption_controls.push(CaptionRegion {
                            control,
                            bounds: bounds(selector)?,
                        });
                    }
                    Some(result)
                })();
                *regions.borrow_mut() = measured;
            })
            .child(native)
            .build()
    }

    #[cfg(any(target_os = "macos", target_arch = "wasm32", target_os = "ios"))]
    #[expect(
        clippy::unused_self,
        reason = "the other platforms draw their controls from the title bar's state"
    )]
    fn controls(&self, _theme: &ArtisanTheme, _window: &ObservedWindowState) -> Option<Element> {
        None
    }

    #[cfg(not(any(target_os = "macos", target_arch = "wasm32", target_os = "ios")))]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "macOS and the browser draw no window controls of their own, so their builds have none to return"
    )]
    fn controls(&self, theme: &ArtisanTheme, window: &ObservedWindowState) -> Option<Element> {
        let stroke = crate::measure::narrow(window.zoom / window.scale_factor);
        Some(
            Container::row()
                .height(Length::Pct(100.0))
                .style(Style::new().flex_shrink(0.0))
                .child(self.button(theme, CaptionControl::Minimize, window.maximized, stroke))
                .child(self.button(theme, CaptionControl::Maximize, window.maximized, stroke))
                .child(self.button(theme, CaptionControl::Close, window.maximized, stroke))
                .build()
                .debug_selector(crate::ui::backdrop::WINDOW_CONTROLS),
        )
    }

    #[cfg(not(any(target_os = "macos", target_arch = "wasm32", target_os = "ios")))]
    fn button(
        &self,
        theme: &ArtisanTheme,
        control: CaptionControl,
        maximized: bool,
        stroke: f32,
    ) -> Element {
        let (selector, label, caption) = match (control, maximized) {
            (CaptionControl::Minimize, _) => (MIN, "Minimize window", Caption::Minimize),
            (CaptionControl::Maximize, true) => (MAX, "Restore window", Caption::Restore),
            (CaptionControl::Maximize, false) => (MAX, "Maximize window", Caption::Maximize),
            (CaptionControl::Close, _) => (CLOSE, "Close window", Caption::Close),
        };
        let actions = Rc::clone(&self.actions);
        let hovered = Rc::clone(&self.hovered);
        let changed = Rc::clone(&self.changed);
        CaptionButton::new(selector, *theme, caption, label)
            .stroke(stroke)
            .lit(self.hovered.get() == Some(control))
            .on_activate(move |event| {
                if matches!(event.source, Some(ActivationSource::Keyboard(_))) {
                    actions.borrow_mut().push_back(control);
                }
            })
            .on_hover(move |value| {
                let before = hovered.get();
                if value {
                    hovered.set(Some(control));
                } else if hovered.get() == Some(control) {
                    hovered.set(None);
                }
                changed.set(changed.get() || hovered.get() != before);
            })
            .build()
            .debug_selector(selector)
    }
}

fn drag(selector: &'static str) -> Element {
    Container::new()
        .width(Length::Pct(0.0))
        .height(Length::Pct(100.0))
        .style(Style::new().flex_grow(1.0))
        .build()
        .debug_selector(selector)
}

#[must_use]
pub(crate) fn pinned_height(height: f32, zoom: f64) -> f32 {
    height / crate::measure::narrow(zoom)
}

pub fn below_workspace_bar(
    theme: &ArtisanTheme,
    window: &ObservedWindowState,
    content: impl FnOnce(aqua_core::Size) -> Element,
) -> Element {
    let top = pinned_height(crate::frame::strip::bar_height(theme), window.zoom);
    let size = aqua_core::Size::new(
        crate::measure::narrow(window.inner_size.width),
        crate::measure::narrow(window.inner_size.height) - top,
    );
    Container::new()
        .width(size.w)
        .height(size.h)
        .clip(true)
        .style(Style::new().absolute_at(Some(0.0), Some(top), None, None))
        .child(content(size))
        .build()
}
