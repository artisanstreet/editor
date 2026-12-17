#![expect(
    clippy::disallowed_types,
    reason = "the safe area comes from the platform, not from a spacing token"
)]

use crate::shell::layout::Size;
use crate::ui::form::Form;
use aqua_protocol::{Band, BarEdge, Bend, ControlBar, Fold, Posture, ViewInsets};

pub(crate) const LIST_WIDTH: f32 = 320.0;
pub(crate) const TALL_LIST_WIDTH: f32 = 280.0;
const SIDEWAYS_FROM: f32 = 560.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub start: f32,
    pub end: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crease {
    pub span: Span,
    pub bend: Bend,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub edge: BarEdge,
    pub width: f32,
    pub clear: Span,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Duo {
    Closed(Bar),
    Book(Bar, Crease),
    Tall(Header, Crease),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns {
    pub list: f32,
    pub gap: f32,
}

impl Crease {
    fn of(hinge: Band, bend: Bend, page_start: f64) -> Self {
        Self {
            span: Span {
                start: crate::measure::narrow(hinge.start - page_start),
                end: crate::measure::narrow(hinge.end - page_start),
            },
            bend,
        }
    }

    #[must_use]
    pub fn bent(self) -> Option<Span> {
        match self.bend {
            Bend::Bent => Some(self.span),
            Bend::Flat => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Clearance {
    pub above: f32,
    pub below: f32,
}

impl Span {
    #[must_use]
    pub fn clearance(self, area: Self) -> Clearance {
        if area.end - self.end >= self.start - area.start {
            Clearance {
                above: self.end - area.start,
                below: 0.0,
            }
        } else {
            Clearance {
                above: 0.0,
                below: area.end - self.start,
            }
        }
    }
}

impl From<ControlBar> for Bar {
    fn from(bar: ControlBar) -> Self {
        Self {
            edge: bar.edge,
            width: crate::measure::narrow(bar.width),
            clear: Span {
                start: crate::measure::narrow(bar.clear.start),
                end: crate::measure::narrow(bar.clear.end),
            },
        }
    }
}

impl Duo {
    #[must_use]
    pub fn of(posture: Posture, insets: ViewInsets) -> Option<Self> {
        match (posture.bar, posture.fold) {
            (Some(bar), Some(Fold::Upright(hinge, bend))) => {
                Some(Self::Book(bar.into(), Crease::of(hinge, bend, insets.left)))
            }
            (Some(bar), Some(Fold::Level(..)) | None) => Some(Self::Closed(bar.into())),
            (None, Some(Fold::Level(hinge, bend))) => Some(Self::Tall(
                Header {
                    height: crate::measure::narrow(insets.top),
                },
                Crease::of(hinge, bend, 0.0),
            )),
            (None, Some(Fold::Upright(..)) | None) => None,
        }
    }

    #[must_use]
    pub const fn bar(self) -> Option<Bar> {
        match self {
            Self::Closed(bar) | Self::Book(bar, _) => Some(bar),
            Self::Tall(..) => None,
        }
    }

    #[must_use]
    pub const fn sheet_lead(self) -> f32 {
        match self {
            Self::Tall(header, _) => header.height,
            Self::Closed(_) | Self::Book(..) => 0.0,
        }
    }

    #[must_use]
    pub fn upright_fold(self) -> Option<Span> {
        match self {
            Self::Book(_, crease) => crease.bent(),
            Self::Closed(_) | Self::Tall(..) => None,
        }
    }

    #[must_use]
    pub fn stage_clearance(self, window_height: f32) -> Clearance {
        match self {
            Self::Tall(header, crease) => crease.bent().map_or_else(Clearance::default, |fold| {
                fold.clearance(Span {
                    start: header.height + crate::frame::view::PHONE_PADDING,
                    end: window_height - crate::frame::view::SHEET_PADDING,
                })
            }),
            Self::Closed(_) | Self::Book(..) => Clearance::default(),
        }
    }

    #[must_use]
    pub fn columns(self, edge: f32) -> Option<Columns> {
        match self {
            Self::Closed(_) => None,
            Self::Book(_, crease) => Some(match crease.bent() {
                Some(span) => Columns {
                    list: span.start + edge,
                    gap: span.end - span.start - edge,
                },
                None => Columns {
                    list: LIST_WIDTH,
                    gap: 0.0,
                },
            }),
            Self::Tall(..) => Some(Columns {
                list: TALL_LIST_WIDTH,
                gap: 0.0,
            }),
        }
    }

    #[must_use]
    pub fn page_form(self, page: Size, sheet_width: f32) -> Form {
        match self {
            Self::Closed(_) if page.width >= SIDEWAYS_FROM => Form::Short,
            Self::Closed(_) | Self::Book(..) | Self::Tall(..) => Form::of(sheet_width, page.height),
        }
    }

    #[must_use]
    pub fn entry_form(self, page: Size) -> Form {
        match self {
            Self::Closed(_) => self.page_form(page, page.width),
            Self::Book(..) | Self::Tall(..) => page.form(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayInsets {
    pub resting: aqua_core::Insets,
    pub beside: Option<aqua_core::Insets>,
}

impl OverlayInsets {
    #[must_use]
    pub const fn whole(resting: aqua_core::Insets) -> Self {
        Self {
            resting,
            beside: None,
        }
    }
}

#[must_use]
pub fn overlay_insets(page: aqua_core::Insets, window: Size, duo: Option<Duo>) -> OverlayInsets {
    match duo {
        Some(Duo::Book(_, crease)) => crease.bent().map_or_else(
            || OverlayInsets::whole(page),
            |span| OverlayInsets {
                resting: aqua_core::Insets {
                    left: page.left + span.end,
                    ..page
                },
                beside: Some(aqua_core::Insets {
                    right: window.width - page.left - span.start,
                    ..page
                }),
            },
        ),
        Some(Duo::Tall(_, crease)) => crease.bent().map_or_else(
            || OverlayInsets::whole(page),
            |span| {
                let upper = aqua_core::Insets {
                    bottom: window.height - span.start,
                    ..page
                };
                let lower = aqua_core::Insets {
                    top: span.end,
                    ..page
                };
                let clearance = span.clearance(Span {
                    start: page.top,
                    end: window.height - page.bottom,
                });
                if clearance.above > 0.0 {
                    OverlayInsets {
                        resting: lower,
                        beside: Some(upper),
                    }
                } else {
                    OverlayInsets::whole(upper)
                }
            },
        ),
        Some(Duo::Closed(_)) | None => OverlayInsets::whole(page),
    }
}

#[must_use]
pub fn entry_insets(page: aqua_core::Insets, window: Size, duo: Duo) -> aqua_core::Insets {
    match duo {
        Duo::Closed(_) if window.width >= SIDEWAYS_FROM => page,
        Duo::Closed(bar) => aqua_core::Insets {
            left: 0.0,
            right: 0.0,
            top: bar.clear.start,
            ..page
        },
        Duo::Book(_, crease) => aqua_core::Insets {
            left: 0.0,
            right: crease
                .bent()
                .map_or(0.0, |span| window.width - page.left - span.start),
            ..page
        },
        Duo::Tall(..) => overlay_insets(page, window, Some(duo)).resting,
    }
}

#[must_use]
pub fn workspace_insets(page: aqua_core::Insets, duo: Option<Duo>) -> aqua_core::Insets {
    match duo {
        Some(Duo::Tall(..)) => aqua_core::Insets { top: 0.0, ..page },
        Some(Duo::Closed(_) | Duo::Book(..)) | None => page,
    }
}
