use crate::core::client::Outdated;
use crate::core::host::ForgeUpdate;
use crate::core::store::PairAgain;
use crate::core::{
    ConnectionStatus, Core, HostData, HostId, Outage, Problem, Screen, SettingsPage,
};
use crate::ui::chrome::glide::CubicBezier;
use crate::ui::kit::hover::{Hover, live};
use crate::ui::kit::{Button, ButtonTone, HitArea, IconSize, Space, Spaced, TextRole};
use crate::ui::shimmer_text::ShimmerText;
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{LiveRegion, Role, Transform2D};
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use editor_assets::AssetId;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use web_time::Instant;

pub const GRACE: Duration = Duration::from_millis(1500);
pub const LEAVE: Duration = Duration::from_millis(260);
const RETURN: Duration = Duration::from_millis(320);
pub const SETTLE: Duration = Duration::from_millis(700);
pub const EXPLAIN_AFTER: Duration = Duration::from_secs(5);
const CROSSFADE: Duration = Duration::from_millis(500);
const SHEEN_PERIOD: Duration = Duration::from_millis(2600);
const EXPLAIN_FADE: Duration = Duration::from_millis(500);
const GEAR_DELAY: Duration = Duration::from_millis(300);
const GEAR_FADE: Duration = Duration::from_millis(400);
const SHEEN_HALF_WIDTH: f32 = 0.51;
const SHEEN_TRAVEL: f32 = 2.0;
const REVEAL_EDGE: f32 = 0.6;
const INK_LEVELS: f32 = 64.0;
const SHRUNK: f32 = 0.975;
const GEAR_SIZE: f32 = 40.0;
const GEAR_INSET: f32 = 12.0;
const GEAR_RISE: f32 = 6.0;
const MESSAGE_RISE: f32 = 3.0;
const MESSAGE_WIDTH: f32 = 360.0;
const LEAVING: CubicBezier = CubicBezier::new(0.4, 0.0, 1.0, 1.0);
const ARRIVING: CubicBezier = CubicBezier::new(0.0, 0.0, 0.2, 1.0);
const STANDARD: CubicBezier = CubicBezier::new(0.4, 0.0, 0.2, 1.0);
const GENTLE: CubicBezier = CubicBezier::new(0.45, 0.0, 0.55, 1.0);

pub const SCREEN: &str = "lost-screen";
pub(crate) const COVER: &str = "lost-cover";
pub(crate) const BODY: &str = "workspace-body";
pub const WORDMARK: &str = "lost-wordmark";
pub const GEAR: &str = "lost-settings";
pub const FIX: &str = "lost-fix";
const RESTARTING: &str = "lost-restarting";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connected,
    Suspect { since: Instant },
    Away { since: Instant },
    Returning { since: Instant, away: Instant },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Live,
    Down,
    NoMachines,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Workspace {
    pub(crate) opacity: f32,
    pub(crate) scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    Uncovered,
    Leaving,
    Alone,
    Returning,
}

impl Phase {
    #[must_use]
    pub fn next(self, reach: Reach, ever_live: bool, now: Instant, reduced: bool) -> Self {
        match (self, reach) {
            (Self::Connected | Self::Suspect { .. }, Reach::Live | Reach::NoMachines) => {
                Self::Connected
            }
            (Self::Connected, Reach::Down) if ever_live => Self::Suspect { since: now },
            (Self::Connected, Reach::Down) => Self::Away {
                since: now.checked_sub(LEAVE).unwrap_or(now),
            },
            (Self::Suspect { since }, Reach::Down) if now >= since + GRACE => Self::Away {
                since: since + GRACE,
            },
            (Self::Suspect { since }, Reach::Down) => Self::Suspect { since },
            (Self::Away { .. }, Reach::Live | Reach::NoMachines) if reduced => Self::Connected,
            (Self::Away { since }, Reach::Live | Reach::NoMachines) => Self::Returning {
                since: now,
                away: since,
            },
            (Self::Away { since }, Reach::Down) => Self::Away { since },
            (Self::Returning { .. }, Reach::Down) => Self::Away { since: now },
            (Self::Returning { since, .. }, Reach::Live | Reach::NoMachines)
                if reduced || now >= since + SETTLE =>
            {
                Self::Connected
            }
            (returning @ Self::Returning { .. }, Reach::Live | Reach::NoMachines) => returning,
        }
    }

    #[must_use]
    pub fn workspace(self, now: Instant, reduced: bool) -> Option<Workspace> {
        let shown = |progress: f32| Workspace {
            opacity: progress,
            scale: (1.0 - SHRUNK).mul_add(progress, SHRUNK),
        };
        match self {
            Self::Connected | Self::Suspect { .. } => Some(shown(1.0)),
            Self::Away { .. } if reduced => None,
            Self::Away { since } => {
                let left = 1.0 - eased(LEAVING, now, since, LEAVE);
                (left > 0.0).then(|| shown(left))
            }
            Self::Returning { since, .. } => Some(shown(eased(ARRIVING, now, since, RETURN))),
        }
    }

    #[must_use]
    pub(crate) fn standing(self, now: Instant, reduced: bool) -> Standing {
        match self {
            Self::Connected | Self::Suspect { .. } => Standing::Uncovered,
            Self::Away { .. } if self.workspace(now, reduced).is_some() => Standing::Leaving,
            Self::Away { .. } => Standing::Alone,
            Self::Returning { .. } => Standing::Returning,
        }
    }

    #[must_use]
    pub fn explained(self, now: Instant, reduced: bool) -> f32 {
        match self {
            Self::Away { since } if reduced => {
                if now >= since + EXPLAIN_AFTER {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Away { since } => eased(GENTLE, now, since + EXPLAIN_AFTER, EXPLAIN_FADE),
            Self::Connected | Self::Suspect { .. } | Self::Returning { .. } => 0.0,
        }
    }

    #[must_use]
    fn gear(self, now: Instant, reduced: bool) -> f32 {
        match self {
            Self::Away { since } if reduced => {
                if now >= since + EXPLAIN_AFTER {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Away { since } => {
                eased(ARRIVING, now, since + EXPLAIN_AFTER + GEAR_DELAY, GEAR_FADE)
            }
            Self::Connected | Self::Suspect { .. } | Self::Returning { .. } => 0.0,
        }
    }

    #[must_use]
    pub fn ink(self, across: f32, now: Instant, reduced: bool) -> f32 {
        match self {
            Self::Connected | Self::Suspect { .. } => 1.0,
            Self::Away { .. } if reduced => 0.0,
            Self::Away { since } => {
                let solid = 1.0 - eased(STANDARD, now, since + LEAVE, CROSSFADE);
                (1.0 - solid).mul_add(sheen(across, now, since + LEAVE), solid)
            }
            Self::Returning { .. } if reduced => 1.0,
            Self::Returning { since, away } => {
                let front =
                    SHEEN_TRAVEL.mul_add(eased(STANDARD, now, since, SETTLE), -(REVEAL_EDGE + 0.2));
                let solid = (1.0 - (across - front) / REVEAL_EDGE).clamp(0.0, 1.0);
                (1.0 - solid).mul_add(sheen(across, now, away + LEAVE), solid)
            }
        }
    }

    #[must_use]
    fn deadline(self, now: Instant, reduced: bool) -> Option<Instant> {
        let deadline = match self {
            Self::Suspect { since } => Some(since + GRACE),
            Self::Away { since } if reduced => Some(since + EXPLAIN_AFTER),
            Self::Connected | Self::Away { .. } | Self::Returning { .. } => None,
        };
        deadline.filter(|deadline| *deadline > now)
    }

    #[must_use]
    const fn animating(self, reduced: bool) -> bool {
        !reduced && matches!(self, Self::Away { .. } | Self::Returning { .. })
    }
}

fn eased(curve: CubicBezier, now: Instant, start: Instant, length: Duration) -> f32 {
    let elapsed = now.saturating_duration_since(start).as_secs_f64();
    crate::measure::narrow(curve.sample(elapsed / length.as_secs_f64()))
}

fn sheen(across: f32, now: Instant, start: Instant) -> f32 {
    let Some(elapsed) = now.checked_duration_since(start) else {
        return 0.0;
    };
    let cycle =
        crate::measure::narrow((elapsed.as_secs_f64() / SHEEN_PERIOD.as_secs_f64()).fract());
    let centre = SHEEN_TRAVEL.mul_add(cycle, -0.5);
    let distance = (across - centre).abs() / SHEEN_HALF_WIDTH;
    if distance >= 1.0 {
        0.0
    } else {
        (distance * std::f32::consts::PI).cos().mul_add(0.5, 0.5)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    pub left: f32,
    pub right: f32,
    pub level: f32,
}

#[must_use]
pub fn slices(origin: f32, width: f32, scale: f32, ink: impl Fn(f32) -> f32) -> Vec<Slice> {
    let first = crate::measure::saturate((origin * scale).floor());
    let last = crate::measure::saturate(((origin + width) * scale).ceil());
    let mut slices: Vec<Slice> = Vec::new();
    for column in first..last {
        let column = crate::measure::exact(column);
        let centre = (column + 0.5) / scale;
        let level =
            (ink((centre - origin) / width).clamp(0.0, 1.0) * INK_LEVELS).round() / INK_LEVELS;
        let left = column / scale - origin;
        let right = (column + 1.0) / scale - origin;
        match slices.last_mut() {
            Some(slice) if (slice.level - level).abs() < f32::EPSILON => slice.right = right,
            Some(_) | None => slices.push(Slice { left, right, level }),
        }
    }
    slices
}

#[derive(Clone, Copy, Debug)]
struct Presentation {
    phase: Phase,
    drawn_at: Instant,
}

#[derive(Debug, Default)]
pub struct LostScreen {
    presented: Option<Presentation>,
    built: Option<Standing>,
    ever_live: bool,
    settings: Rc<Cell<bool>>,
    fix: Rc<RefCell<Option<(HostId, Fix)>>>,
    editor_update: EditorUpdate,
    pairing: Option<Problem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    UpdateForge,
    UpdateEditor,
    PairAgain,
}

#[derive(Debug, Default)]
pub enum EditorUpdate {
    #[default]
    Idle,
    Started,
    Failed(Problem),
}

#[derive(Debug, PartialEq, Eq)]
enum Advice {
    Restarting {
        computer: String,
    },
    Stuck {
        say: String,
        why: &'static str,
        fix: Option<(Fix, String)>,
    },
}

impl Advice {
    fn spoken(&self) -> String {
        match self {
            Self::Restarting { computer } => restarting(computer),
            Self::Stuck { say, why, .. } => format!("{say} {why}"),
        }
    }

    fn lines(&self, cover: &Cover<'_>) -> Vec<Element> {
        match self {
            Self::Restarting { computer } => vec![
                ShimmerText::new(RESTARTING, restarting(computer), *cover.theme)
                    .reduced_motion(cover.reduced)
                    .truncate()
                    .build(TextRole::Label.style(cover.theme))
                    .aria_hidden(),
            ],
            Self::Stuck { say, why, .. } => vec![
                line(cover.theme, say, cover.theme.colors.text, Line::Say).aria_hidden(),
                line(cover.theme, why, cover.theme.colors.text_muted, Line::Why).aria_hidden(),
            ],
        }
    }

    fn fix(self) -> Option<(Fix, String)> {
        match self {
            Self::Restarting { .. } => None,
            Self::Stuck { fix, .. } => fix,
        }
    }
}

fn restarting(computer: &str) -> String {
    format!("{computer} is restarting Artisan Editor")
}

#[derive(Debug)]
pub struct Cover<'a> {
    pub theme: &'a ArtisanTheme,
    pub scale: f32,
    pub now: Instant,
    pub reduced: bool,
}

impl LostScreen {
    pub fn advance(&mut self, core: &Core, now: Instant, reduced: bool) -> Phase {
        if matches!(
            core.workspace_screen(),
            Screen::Computers | Screen::RemoteDesktop { .. }
        ) || (!self.ever_live && core.opening_saved_conversation())
        {
            self.reset();
            return Phase::Connected;
        }
        let reach = reach(core);
        self.ever_live |= reach == Reach::Live;
        let warm = self.ever_live || has_warm_connecting_host(core);
        let phase = self.phase().next(reach, warm, now, reduced);
        self.presented = Some(Presentation {
            phase,
            drawn_at: now,
        });
        phase
    }

    pub(crate) const fn reset(&mut self) {
        self.presented = None;
        self.built = None;
    }

    pub(crate) const fn build(&mut self, standing: Standing) {
        self.built = Some(standing);
    }

    #[must_use]
    pub(crate) const fn built(&self) -> Option<Standing> {
        self.built
    }

    #[must_use]
    fn phase(&self) -> Phase {
        self.presented.map_or(Phase::Connected, |view| view.phase)
    }

    pub fn dispatch(&mut self, core: &mut Core) -> bool {
        if self.settings.replace(false) {
            core.navigate(Screen::Settings(SettingsPage::General));
        }
        let Some((host, fix)) = self.fix.borrow_mut().take() else {
            return false;
        };
        match fix {
            Fix::UpdateForge => {
                if let Some(host) = core.host_mut(&host) {
                    host.update_forge();
                }
            }
            Fix::UpdateEditor => self.update_editor(core),
            Fix::PairAgain => {
                self.pairing = None;
                match core.pair_again(&host) {
                    Ok(PairAgain::Pairing) => {}
                    Ok(PairAgain::NeedsInvitation) => {
                        core.navigate(Screen::Settings(SettingsPage::Hosts));
                    }
                    Err(error) => {
                        tracing::warn!(
                            %host,
                            error = %::diagnostics::chain(&error),
                            "couldn't pair with Forge again"
                        );
                        self.pairing = Some(Problem::caused_by("Couldn't pair again.", &error));
                    }
                }
            }
        }
        true
    }

    #[cfg(target_os = "ios")]
    fn update_editor(&mut self, _core: &Core) {
        self.editor_update = EditorUpdate::Failed(Problem::new(
            "Install the latest Artisan Editor on this device.".to_owned(),
        ));
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
    fn update_editor(&mut self, core: &Core) {
        self.editor_update = match core.update_editor() {
            Ok(()) => EditorUpdate::Started,
            Err(error) => {
                tracing::warn!(
                    error = %::diagnostics::chain(&error),
                    "couldn't start updating the Editor"
                );
                EditorUpdate::Failed(Problem::caused_by("Couldn't start the update.", &error))
            }
        };
    }

    #[cfg(target_arch = "wasm32")]
    fn update_editor(&mut self, _core: &Core) {
        let reloaded = web_sys::window()
            .expect("invariant: the browser Editor runs in a window")
            .location()
            .reload();
        self.editor_update = match reloaded {
            Ok(()) => EditorUpdate::Started,
            Err(error) => {
                EditorUpdate::Failed(Problem::new(format!("Couldn't reload the page: {error:?}")))
            }
        };
    }

    #[must_use]
    pub(crate) fn deadline(&self, reduced: bool) -> Option<Instant> {
        let view = self.presented?;
        view.phase.deadline(view.drawn_at, reduced)
    }

    #[must_use]
    pub(crate) fn needs_redraw(&self, now: Instant, reduced: bool) -> bool {
        self.animating(reduced) || self.deadline(reduced).is_some_and(|due| now >= due)
    }

    #[must_use]
    pub(crate) fn animating(&self, reduced: bool) -> bool {
        self.phase().animating(reduced)
    }

    #[must_use]
    pub fn cover(&self, core: &Core, cover: &Cover<'_>) -> Element {
        let phase = self.phase();
        let explained = phase.explained(cover.now, cover.reduced);
        let gear = phase.gear(cover.now, cover.reduced);
        let stuck = stuck(core);
        let advice = stuck.as_ref().map_or_else(connecting, |(host, outage)| {
            advise(host, outage, &self.editor_update, self.pairing.as_ref())
        });
        let message = Container::column()
            .style(
                Style::new()
                    .align(AlignItems::CENTER)
                    .max_width(Length::Px(MESSAGE_WIDTH))
                    .opacity(explained)
                    .transform(Transform2D::translate(
                        0.0,
                        MESSAGE_RISE * (1.0 - explained),
                    )),
            )
            .children(advice.lines(cover))
            .build()
            .role(Role::Text)
            .aria_label(advice.spoken())
            .aria_live(LiveRegion::Polite);
        let fix = advice.fix().zip(stuck).map(|((fix, label), (host, _))| {
            let pressed = Rc::clone(&self.fix);
            let host = host.id.clone();
            Button::text(FIX, *cover.theme, ButtonTone::Primary, label)
                .on_activate(move |_| *pressed.borrow_mut() = Some((host.clone(), fix)))
                .build()
                .debug_selector(FIX)
        });
        let message = Container::column()
            .style(Style::new().align(AlignItems::CENTER))
            .spaced(Space::S16)
            .child(message)
            .children(fix)
            .build();
        let mut layer = Container::new()
            .style(
                Style::new()
                    .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER),
            )
            .child(wordmark(phase, cover))
            .children((explained > 0.0).then_some(message));
        if gear > 0.0 {
            layer = layer.child(self.gear(cover.theme, gear));
        }
        layer.build().with_key(COVER).debug_selector(SCREEN)
    }

    fn gear(&self, theme: &ArtisanTheme, shown: f32) -> Element {
        let settings = Rc::clone(&self.settings);
        Container::new()
            .width(GEAR_SIZE)
            .height(GEAR_SIZE)
            .style(
                Style::new()
                    .absolute_at(Some(GEAR_INSET), None, None, Some(GEAR_INSET))
                    .opacity(shown)
                    .transform(Transform2D::translate(0.0, GEAR_RISE * (1.0 - shown))),
            )
            .child(live::track(
                HitArea::new(GEAR, theme, Role::Button, "Settings")
                    .child(live::layer(Hover::Neutral, theme, 10.0, false))
                    .child(
                        Container::new()
                            .style(
                                Style::new()
                                    .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                                    .align(AlignItems::CENTER)
                                    .justify(JustifyContent::CENTER),
                            )
                            .child(IconSize::Md.glyph(
                                AssetId::TABLER_SETTINGS,
                                theme.colors.text_muted.to_reference_paint(),
                            ))
                            .build()
                            .exclude_from_hit_testing(),
                    )
                    .on_activate(move || settings.set(true))
                    .build()
                    .debug_selector(GEAR),
            ))
            .build()
    }
}

fn reach(core: &Core) -> Reach {
    let mut hosts = core.hosts().map(|(_, host)| host).peekable();
    if hosts.peek().is_none() {
        return Reach::NoMachines;
    }
    if hosts.any(|host| host.status == ConnectionStatus::Live) {
        Reach::Live
    } else {
        Reach::Down
    }
}

fn has_warm_connecting_host(core: &Core) -> bool {
    core.hosts()
        .any(|(_, host)| host.status == ConnectionStatus::Connecting && host.has_cached_workspace())
}

const BACK: &str = "We're doing everything we can to get it back online.";
const RECONNECT: &str = "We'll reconnect as soon as it's back online.";
const REMOVED: &str = "Sign in on that computer to add it again.";
const OVER_QUOTA: &str = "Your account has used all of this month's remote data.";

fn stuck(core: &Core) -> Option<(&HostData, Outage)> {
    fn outage(host: &HostData) -> Option<(&HostData, Outage)> {
        host.outage().map(|outage| (host, outage))
    }
    core.active_host()
        .and_then(outage)
        .or_else(|| core.hosts().find_map(|(_, host)| outage(host)))
}

fn connecting() -> Advice {
    Advice::Stuck {
        say: "Connecting to Forge.".to_owned(),
        why: "This is taking a little longer than usual.",
        fix: None,
    }
}

#[must_use]
fn advise(
    host: &HostData,
    outage: &Outage,
    editor: &EditorUpdate,
    pairing: Option<&Problem>,
) -> Advice {
    let name = &host.name;
    let advice = |say: String, why: &'static str, fix: Option<(Fix, String)>| Advice::Stuck {
        say,
        why,
        fix,
    };
    match outage {
        Outage::Unauthorized => advice(
            format!("{name} doesn't recognise this Editor."),
            pairing.map_or("Pair it again to reconnect.", |_| "Couldn't pair again."),
            Some((Fix::PairAgain, "Pair again".to_owned())),
        ),
        Outage::Incompatible(Outdated::Editor) => match editor {
            EditorUpdate::Idle => advice(
                "This Editor is outdated.".to_owned(),
                "Update it to reconnect.",
                Some((Fix::UpdateEditor, "Update the Editor".to_owned())),
            ),
            EditorUpdate::Started => advice(
                "The Editor is updating.".to_owned(),
                "It opens again when the update is done.",
                None,
            ),
            EditorUpdate::Failed(_) => advice(
                "This Editor is outdated.".to_owned(),
                "Couldn't start the update.",
                Some((Fix::UpdateEditor, "Update the Editor".to_owned())),
            ),
        },
        Outage::Incompatible(outdated @ (Outdated::Forge | Outdated::Unclear)) => {
            let outdated = match outdated {
                Outdated::Unclear => format!("{name} and the Editor are on different versions."),
                Outdated::Forge | Outdated::Editor => format!("{name} is outdated."),
            };
            let ask = || Some((Fix::UpdateForge, format!("Ask {name} to update")));
            match host.forge_update() {
                ForgeUpdate::Idle => advice(outdated, "Update it to reconnect.", ask()),
                ForgeUpdate::Asking(_) => advice(outdated, "Asking it to update.", None),
                ForgeUpdate::Updating => advice(format!("{name} is updating."), RECONNECT, None),
                ForgeUpdate::Unsupported => advice(
                    outdated,
                    "Run `ae services update` on that computer to reconnect.",
                    None,
                ),
                ForgeUpdate::Failed(_) => advice(outdated, "Couldn't ask it to update.", ask()),
            }
        }
        Outage::WslStopped { .. } | Outage::ForgeStopped { restarting: true } => {
            Advice::Restarting {
                computer: name.clone(),
            }
        }
        Outage::WslHung { distro } => advice(format!("{distro} isn't responding."), BACK, None),
        Outage::ForgeStopped { restarting: false } => {
            advice("Forge isn't running.".to_owned(), RECONNECT, None)
        }
        Outage::ForgeStalled => advice("Forge isn't answering.".to_owned(), BACK, None),
        Outage::MachineOffline { machine } => {
            advice(format!("{machine} is offline."), RECONNECT, None)
        }
        Outage::MachineRemoved { machine } => advice(
            format!("{machine} was removed from your account."),
            REMOVED,
            None,
        ),
        Outage::OverQuota { machine } => {
            advice(format!("{machine} can't be reached."), OVER_QUOTA, None)
        }
    }
}

#[derive(Clone, Copy)]
enum Line {
    Say,
    Why,
}

fn line(theme: &ArtisanTheme, words: &str, ink: Oklch, kind: Line) -> Element {
    let role = match kind {
        Line::Say => TextRole::LabelStrong,
        Line::Why => TextRole::Label,
    };
    role.text(theme, words.to_owned())
        .hsl_color(ink.to_reference_text_color())
        .wrap(true)
        .build()
}

fn wordmark(phase: Phase, cover: &Cover<'_>) -> Element {
    let (left, top) = crate::frame::view::wordmark_origin();
    let (width, height) = crate::frame::view::wordmark_size();
    let base = cover.theme.colors.text_muted;
    let peak = cover.theme.colors.text;
    let rows = crate::frame::wordmark::Wordmark::default().shown(cover.now);
    let overhang = crate::frame::view::WORDMARK_INK_RISE;
    let layers = slices(left, width, cover.scale, |across| {
        phase.ink(across, cover.now, cover.reduced)
    })
    .into_iter()
    .map(|slice| {
        Container::new()
            .style(
                Style::new()
                    .absolute_at(Some(slice.left), Some(-overhang), None, Some(0.0))
                    .width(Length::Px(slice.right - slice.left))
                    .clip(true),
            )
            .child(
                Container::new()
                    .style(Style::new().absolute_at(Some(-slice.left), Some(overhang), None, None))
                    .child(crate::frame::view::wordmark_ink(
                        cover.theme,
                        &rows,
                        base.animate_to(peak, slice.level),
                    ))
                    .build(),
            )
            .build()
    });
    Container::new()
        .width(width)
        .height(height)
        .style(Style::new().absolute_at(Some(left), Some(top), None, None))
        .children(layers)
        .build()
        .with_key(WORDMARK)
        .debug_selector(WORDMARK)
        .role(Role::ProgressIndicator)
        .aria_label("Artisan")
}

#[must_use]
pub(crate) fn shrink(workspace: Workspace, viewport: crate::shell::layout::Size) -> Transform2D {
    let x = viewport.width / 2.0;
    let y = viewport.height * 0.45;
    Transform2D::translate(-x, -y)
        .then(Transform2D::scale(workspace.scale, workspace.scale))
        .then(Transform2D::translate(x, y))
}
