use crate::ui::kit::surface::tint;
use crate::ui::kit::{IconSize, Space, Spaced, TextRole, Tone};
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

const BANNER_KEY: &str = "uncached-thread-banner";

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
        "Cache expired · Next message may use {} tokens",
        token_count(context_tokens)
    )
}

pub(super) fn banner(theme: &ArtisanTheme, context_tokens: u64) -> Element {
    let color = tint(theme, Tone::Warning);
    Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S6)
        .padded(Space::S6)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER)
                .flex_shrink(0.0)
                .background_paint(BackgroundPaint::Solid(
                    color.at(Opacity::ToneTint).to_reference_paint(),
                )),
        )
        .child(IconSize::Sm.glyph(
            AssetId::TABLER_ALERT_TRIANGLE,
            color.at(Opacity::ToneIcon).to_reference_paint(),
        ))
        .child(
            TextRole::Label
                .text(theme, body(context_tokens))
                .hsl_color(color.to_reference_text_color())
                .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                .style(Style::new().min_width(Length::Px(0.0)).flex_shrink(1.0))
                .build(),
        )
        .build()
        .with_key(BANNER_KEY)
        .aria_live(LiveRegion::Polite)
}
