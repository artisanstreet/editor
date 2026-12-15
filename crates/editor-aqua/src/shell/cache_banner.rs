use crate::ui::hint_card::{Phrase, phrase_text};
use crate::ui::kit::{IconSize, Space, Spaced, Surface, TextRole};
use crate::ui::theme::ArtisanTheme;
use aqua_core::LiveRegion;
use aqua_ui::AlignItems;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::Style;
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

pub(super) fn warning(theme: &ArtisanTheme, run: &Run, now: Timestamp) -> Option<Element> {
    let CacheState::Cold { context_tokens } = state(run, now) else {
        return None;
    };
    let heading = Container::row()
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(IconSize::Lg.glyph(
            AssetId::TABLER_ALERT_CIRCLE,
            theme.colors.amber.text.to_reference_paint(),
        ))
        .child(
            TextRole::Title
                .text(theme, "Token cache has expired")
                .wrap(true)
                .build(),
        )
        .build();
    let message = phrase_text(theme, TextRole::Label, &[
        Phrase::Muted("Artisan Editor determined that this chat is no longer cached. Your next message may cost ".into()),
        Phrase::Strong(token_count(context_tokens)),
        Phrase::Muted("\u{a0}tokens.".into()),
    ]);
    let content = Container::column()
        .padded(Space::S8)
        .spaced(Space::S8)
        .child(heading)
        .child(message)
        .build();
    Some(
        Surface::Inset
            .build(theme, vec![content])
            .with_key(BANNER_KEY)
            .aria_live(LiveRegion::Polite),
    )
}
