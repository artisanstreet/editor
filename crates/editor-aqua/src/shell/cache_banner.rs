use crate::ui::kit::surface::tint;
use crate::ui::kit::{Button, ButtonTone, IconSize, Space, Spaced, Surface, TextRole, Tone};
use crate::ui::theme::{ArtisanTheme, Opacity};
use aqua::style::BackgroundPaint;
use aqua_core::LiveRegion;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use artisan_api::{Run, RunId, RunState, ThreadId, Timestamp};
use editor_assets::AssetId;
use std::time::Duration;

pub const MIN_CONTEXT_TOKENS: u64 = 100_000;
pub const DEFAULT_TTL_SECONDS: u64 = 3_600;

const SURFACE: Surface = Surface::Callout(Tone::Warning);
const BANNER_KEY: &str = "uncached-thread-banner";
pub const NEW_THREAD_BUTTON_KEY: &str = "uncached-new-thread";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheState {
    NotApplicable,
    Warm { expires_at: Timestamp },
    Cold { context_tokens: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpiryWatch {
    host: crate::core::HostId,
    thread: ThreadId,
    run: RunId,
    cold: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpiryCheck {
    Idle,
    Schedule(Duration),
    Expired,
}

#[must_use]
pub fn state(run: &Run, now: Timestamp) -> CacheState {
    let RunState::Finished { ended_at, .. } = &run.state else {
        return CacheState::NotApplicable;
    };
    let Some(context_tokens) = run.usage.context_used else {
        return CacheState::NotApplicable;
    };
    if context_tokens < MIN_CONTEXT_TOKENS {
        return CacheState::NotApplicable;
    }
    let ttl_seconds = run
        .usage
        .cache_ttl_seconds
        .filter(|seconds| *seconds > 0)
        .unwrap_or(DEFAULT_TTL_SECONDS);
    let ttl_ms = i64::try_from(ttl_seconds)
        .unwrap_or(i64::MAX)
        .saturating_mul(1_000);
    let expires_at = ended_at.saturating_add(ttl_ms);
    if now >= expires_at {
        CacheState::Cold { context_tokens }
    } else {
        CacheState::Warm { expires_at }
    }
}

pub fn sync_watch(
    watch: &mut Option<ExpiryWatch>,
    host: &crate::core::HostId,
    thread: &ThreadId,
    run: Option<&Run>,
    now: Timestamp,
) -> ExpiryCheck {
    let Some(run) = run else {
        *watch = None;
        return ExpiryCheck::Idle;
    };
    match state(run, now) {
        CacheState::NotApplicable => {
            *watch = None;
            ExpiryCheck::Idle
        }
        CacheState::Warm { expires_at } => {
            *watch = Some(ExpiryWatch {
                host: host.clone(),
                thread: thread.clone(),
                run: run.id.clone(),
                cold: false,
            });
            let remaining_ms = u64::try_from(expires_at.saturating_sub(now))
                .unwrap_or(1)
                .max(1);
            ExpiryCheck::Schedule(Duration::from_millis(remaining_ms))
        }
        CacheState::Cold { .. } => {
            let flipped = watch.as_ref().is_some_and(|previous| {
                !previous.cold
                    && previous.host == *host
                    && previous.thread == *thread
                    && previous.run == run.id
            });
            *watch = Some(ExpiryWatch {
                host: host.clone(),
                thread: thread.clone(),
                run: run.id.clone(),
                cold: true,
            });
            if flipped {
                ExpiryCheck::Expired
            } else {
                ExpiryCheck::Idle
            }
        }
    }
}

#[must_use]
pub fn token_count(tokens: u64) -> String {
    if tokens >= 999_500 {
        let tenths = tokens.saturating_add(50_000) / 100_000;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if frac == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{frac}M")
        }
    } else {
        format!("{}K", tokens.saturating_add(500) / 1_000)
    }
}

#[must_use]
pub fn body(context_tokens: u64) -> String {
    format!(
        "Sending another message to this thread will cost you {} tokens. Start a new thread instead.",
        token_count(context_tokens)
    )
}

#[must_use]
pub(super) fn banner(
    theme: &ArtisanTheme,
    context_tokens: u64,
    on_new_thread: impl Fn() + 'static,
) -> Element {
    let color = tint(theme, Tone::Warning);
    let icon = Container::new()
        .height(TextRole::LabelStrong.style(theme).line_height_px)
        .style(Style::new().align(AlignItems::CENTER).flex_shrink(0.0))
        .child(IconSize::Md.glyph(
            AssetId::TABLER_ALERT_TRIANGLE,
            color.at(Opacity::ToneIcon).to_reference_paint(),
        ))
        .build();
    let headline = TextRole::LabelStrong
        .text(
            theme,
            "Artisan Editor has determined this thread is not cached",
        )
        .hsl_color(color.to_reference_text_color())
        .wrap(true)
        .build();
    let detail = TextRole::Label
        .text(theme, body(context_tokens))
        .hsl_color(theme.colors.text.to_reference_text_color())
        .wrap(true)
        .build();
    let action = Button::text(
        NEW_THREAD_BUTTON_KEY,
        *theme,
        ButtonTone::Neutral,
        "Start new thread",
    )
    .on_activate(move |_| on_new_thread())
    .build();
    let copy = Container::column()
        .spaced(Space::S4)
        .child(headline)
        .child(detail)
        .build();
    let lines = Container::column()
        .spaced(Space::S8)
        .style(
            Style::new()
                .flex_grow(1.0)
                .flex_shrink(1.0)
                .min_width(Length::Pct(0.0)),
        )
        .child(copy)
        .child(
            Container::row()
                .style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::START),
                )
                .child(action)
                .build(),
        )
        .build();
    let content = Container::row()
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::START))
        .child(icon)
        .child(lines)
        .build();
    let notice = SURFACE
        .build(theme, vec![content])
        .style(Style::new().width(Length::Pct(100.0)))
        .with_key(BANNER_KEY)
        .aria_live(LiveRegion::Polite);
    Container::new()
        .radius(SURFACE.radius_px())
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .background_paint(BackgroundPaint::Solid(
                    theme.colors.background.to_reference_paint(),
                )),
        )
        .child(notice)
        .build()
}
