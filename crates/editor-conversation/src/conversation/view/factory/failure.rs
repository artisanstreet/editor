use super::RowFactory;
use crate::conversation::adapter::Action;
use crate::conversation::fold::{Diagnostic, GoalEvent, Recovery, SystemNotice, diagnostic};
use aqua_core::LiveRegion;
use aqua_text::{StyledSpan, TextStyle};
use aqua_ui::AlignItems;
use aqua_ui::element::{Container, Element, Text};
use aqua_ui::style::{Length, Style};
use artisan_api::{EngineId, ErrorKind, Item, ItemId, ItemKind, McpServerIssue, McpServerOrigin};
use editor_assets::AssetId;
use editor_ui::engine::engine_icon;
use editor_ui::kit::surface::rimmed;
use editor_ui::kit::{
    Button, ButtonTone, Finish, IconButton, IconButtonSize, IconSize, Space, Spaced, TextRole,
};
use editor_ui::theme::{ArtisanTheme, Oklch};
use std::rc::Rc;

enum Presentation {
    Card(Summary),
    Inline(AssetId, String),
}

impl GoalEvent {
    fn label(self) -> &'static str {
        match self {
            Self::Set => "Goal set",
            Self::Updated => "Goal updated",
            Self::Paused => "Goal paused",
            Self::Blocked => "Goal blocked",
            Self::Complete => "Goal completed",
            Self::Cleared => "Goal cleared",
            Self::UsageLimited => "Goal paused at the usage limit",
            Self::BudgetLimited => "Goal paused at the budget limit",
        }
    }
}

enum Phrase {
    Plain(String),
    Code(String),
}

impl Phrase {
    fn words(&self) -> &str {
        match self {
            Self::Plain(words) | Self::Code(words) => words,
        }
    }
}

fn plain(words: impl Into<String>) -> Vec<Phrase> {
    vec![Phrase::Plain(words.into())]
}

struct Summary {
    title: String,
    body: Vec<Phrase>,
    color: Oklch,
    icon: AssetId,
}

fn engine_name(engine: Option<EngineId>) -> &'static str {
    match engine {
        Some(EngineId::Claude) => "Claude",
        Some(engine) => engine.display_name(),
        None => "The model",
    }
}

fn flagged(theme: &ArtisanTheme, engine: Option<EngineId>, reason: Option<&str>) -> Summary {
    Summary {
        title: format!("{} flagged this request", engine_name(engine)),
        body: reason.map_or_else(
            || plain("Your message was flagged."),
            |reason| {
                vec![
                    Phrase::Plain("Your message was flagged for ".to_owned()),
                    Phrase::Code(reason.to_owned()),
                    Phrase::Plain(".".to_owned()),
                ]
            },
        ),
        color: theme.colors.text,
        icon: engine.map_or(AssetId::TABLER_SHIELD_LOCK, |engine| {
            engine_icon(theme, engine)
        }),
    }
}

fn refusal_text(diagnostic: Diagnostic<'_>) -> (&str, Diagnostic<'_>) {
    let fallback = "The model’s safeguards flagged this request.";
    let Diagnostic::Inline(text) = diagnostic else {
        return (fallback, diagnostic);
    };
    let (summary, details) = text.split_once("\n\n").unwrap_or((text, ""));
    if !summary.starts_with("The model’s safeguards ") {
        return (fallback, diagnostic);
    }
    (
        summary,
        if details.is_empty() {
            Diagnostic::Empty
        } else {
            Diagnostic::Inline(details)
        },
    )
}

fn summary<'a>(
    theme: &ArtisanTheme,
    engine: Option<EngineId>,
    kind: ErrorKind,
    retryable: bool,
    diagnostic: Diagnostic<'a>,
) -> (Summary, Diagnostic<'a>) {
    let colors = &theme.colors;
    let name = engine_name(engine);
    let (title, body, color) = match kind {
        ErrorKind::Api if retryable => (
            format!("{name} couldn’t finish this request"),
            "This may be temporary. You can try again in a moment.",
            colors.red.text,
        ),
        ErrorKind::Api => (
            format!("{name} couldn’t process this request"),
            "The provider returned an error.",
            colors.red.text,
        ),
        ErrorKind::Refusal => {
            let (body, details) = refusal_text(diagnostic);
            return (
                Summary {
                    title: format!("{name} refused this request"),
                    body: plain(body),
                    color: colors.ansi.0[5],
                    icon: AssetId::TABLER_SHIELD_LOCK,
                },
                details,
            );
        }
        ErrorKind::UsageLimit { resets_at } => {
            let body = resets_at
                .and_then(editor_ui::local_time::date_and_time)
                .map_or_else(
                    || "You can continue when your usage limit resets.".to_owned(),
                    |time| format!("The provider scheduled a reset for {time}."),
                );
            return (
                Summary {
                    title: "Usage limit reached".to_owned(),
                    body: plain(body),
                    color: colors.amber.text,
                    icon: AssetId::TABLER_ALERT_CIRCLE,
                },
                Diagnostic::Empty,
            );
        }
        ErrorKind::SignedOut => {
            return (
                Summary {
                    title: format!("{name} isn’t signed in"),
                    body: plain(
                        "Sign in on the computer this thread runs on, then send your message again.",
                    ),
                    color: colors.amber.text,
                    icon: AssetId::TABLER_ALERT_CIRCLE,
                },
                Diagnostic::Empty,
            );
        }
        ErrorKind::MaxTurns => (
            format!("{name} reached the turn limit"),
            "You can continue where you left off with a follow-up message.",
            colors.amber.text,
        ),
        ErrorKind::DiskFull => (
            "The run stopped because disk space was low".to_owned(),
            "You can continue once there’s more space available.",
            colors.red.text,
        ),
        ErrorKind::Execution => (
            "The agent couldn’t finish this step".to_owned(),
            "Some changes may already be in place.",
            colors.red.text,
        ),
    };
    (
        Summary {
            title,
            body: plain(body),
            color,
            icon: AssetId::TABLER_ALERT_CIRCLE,
        },
        diagnostic,
    )
}

fn phrases(theme: &ArtisanTheme, body: &[Phrase]) -> Element {
    let muted = theme.colors.text_muted.to_reference_text_color();
    let label = TextRole::Label.style(theme);
    let spans = body
        .iter()
        .map(|phrase| {
            let (style, color) = match phrase {
                Phrase::Plain(_) => (label.clone(), muted),
                Phrase::Code(_) => (
                    TextStyle {
                        families: TextRole::Code.style(theme).families,
                        letter_spacing_em: Some(0.0),
                        ..label.clone()
                    },
                    theme.colors.text.to_reference_text_color(),
                ),
            };
            StyledSpan::new(phrase.words(), style).hsl_color([
                color.hue_degrees,
                color.saturation,
                color.lightness,
                color.alpha,
            ])
        })
        .collect::<Vec<_>>();
    let sentence = body.iter().map(Phrase::words).collect::<String>();
    Text::new(sentence).spans(spans).wrap(true).build()
}

pub(in crate::conversation::view) fn approval_card(
    theme: &ArtisanTheme,
    content: Element,
) -> Element {
    rimmed(
        theme,
        Space::S16,
        Container::column().padded(Space::S8).child(content).build(),
    )
    .style(
        Style::new()
            .width(Length::Pct(100.0))
            .min_width(Length::Pct(0.0)),
    )
}

impl RowFactory {
    pub(super) fn failure_card(
        &self,
        item: &Item,
        engine: Option<EngineId>,
        state: Recovery,
        expanded: bool,
    ) -> Element {
        let id = &item.id;
        let ItemKind::Error {
            kind,
            message,
            retryable,
        } = &item.kind
        else {
            unreachable!("invariant: failure row {id} belongs to an error")
        };
        let theme = &self.theme;
        let (summary, diagnostic) = summary(theme, engine, *kind, *retryable, diagnostic(message));
        if let (Recovery::Failed, ErrorKind::SignedOut, Some(engine)) = (state, *kind, engine) {
            return self.sign_in_card(id, engine, summary);
        }
        let presentation = match state {
            Recovery::Failed => Presentation::Card(summary),
            Recovery::Retrying => {
                Presentation::Inline(AssetId::TABLER_REFRESH, "Retrying the request".into())
            }
            Recovery::Recovered => {
                Presentation::Inline(AssetId::TABLER_CHECK, "Request completed on retry".into())
            }
            Recovery::Retried => {
                Presentation::Inline(AssetId::TABLER_REFRESH, "Request retried".into())
            }
        };
        self.status_card(id, presentation, diagnostic, expanded)
    }

    fn sign_in_card(&self, id: &ItemId, engine: EngineId, summary: Summary) -> Element {
        let dispatch = Rc::clone(&self.dispatch);
        let sign_in = Container::row()
            .child(
                Button::text(
                    format!("engine-sign-in-{id}"),
                    self.theme,
                    ButtonTone::Neutral,
                    format!("Sign in to {}", engine.display_name()),
                )
                .on_activate(move |_| dispatch(Action::OpenEngineSettings(engine)))
                .build(),
            )
            .build();
        rimmed(
            &self.theme,
            Space::S16,
            self.failure_summary(summary, None, Some(sign_in)),
        )
        .style(Style::new().width(Length::Pct(100.0)))
        .aria_live(LiveRegion::Polite)
    }

    pub(super) fn compaction_warning(&self) -> Element {
        let color = self.theme.colors.amber.text;
        let summary = Summary {
            title: "The conversation couldn’t be summarized".into(),
            body: plain("There may be less room for new messages in this conversation."),
            color,
            icon: AssetId::TABLER_ALERT_CIRCLE,
        };
        rimmed(
            &self.theme,
            Space::S16,
            self.failure_summary(summary, None, None),
        )
        .style(Style::new().width(Length::Pct(100.0)))
        .aria_live(LiveRegion::Polite)
    }

    fn mcp_servers_card(&self, id: &ItemId, servers: &[McpServerIssue]) -> Element {
        let theme = &self.theme;
        let title = match servers {
            [_] => "The following MCP server needs your attention",
            _ => "The following MCP servers need your attention",
        };
        let names = servers.iter().map(|server| {
            let bullet = TextRole::Label
                .text(theme, "•")
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .build();
            let name = TextRole::Label
                .text(theme, server.name.clone())
                .hsl_color(theme.colors.text.to_reference_text_color())
                .wrap(true)
                .build();
            Container::row()
                .spaced(Space::S8)
                .child(bullet)
                .child(name)
                .build()
        });
        let list = Container::column()
            .spaced(Space::S4)
            .children(names)
            .build();
        let in_settings = servers
            .iter()
            .any(|server| server.origin == McpServerOrigin::Artisan);
        let settings = in_settings.then(|| {
            let dispatch = Rc::clone(&self.dispatch);
            Container::row()
                .child(
                    Button::text(
                        format!("mcp-settings-{id}"),
                        self.theme,
                        ButtonTone::Neutral,
                        "Open MCP settings",
                    )
                    .on_activate(move |_| dispatch(Action::OpenMcpSettings))
                    .build(),
                )
                .build()
        });
        rimmed(
            &self.theme,
            Space::S16,
            self.notice_layout(
                AssetId::TABLER_ALERT_CIRCLE,
                theme.colors.amber.text,
                title.to_owned(),
                std::iter::once(list).chain(settings),
                None,
            ),
        )
        .style(Style::new().width(Length::Pct(100.0)))
        .aria_live(LiveRegion::Polite)
    }

    pub(super) fn system_card(
        &self,
        item: &Item,
        engine: Option<EngineId>,
        notice: &SystemNotice,
        width: f32,
        expanded: bool,
    ) -> Element {
        let ItemKind::Notice { text, .. } = &item.kind else {
            unreachable!("invariant: system notice {} belongs to a notice", item.id)
        };
        let details = diagnostic(text);
        let (title, body, details) = match notice {
            SystemNotice::McpServers(servers) => {
                return self.mcp_servers_card(&item.id, servers);
            }
            SystemNotice::Flagged { reason } => {
                return self.status_card(
                    &item.id,
                    Presentation::Card(flagged(&self.theme, engine, reason.as_deref())),
                    Diagnostic::Empty,
                    false,
                );
            }
            SystemNotice::Goal(event) => {
                let icon = if *event == GoalEvent::Complete {
                    AssetId::TABLER_CHECK
                } else {
                    AssetId::TABLER_TARGET_ARROW
                };
                return self.status_card(
                    &item.id,
                    Presentation::Inline(icon, event.label().into()),
                    details,
                    expanded,
                );
            }
            SystemNotice::DiskLow(free) => (
                "Disk space is running low",
                format!("{free} left. Artisan Editor asked the agent to free up space."),
                Diagnostic::Empty,
            ),
            SystemNotice::ImageUnavailable => {
                use editor_ui::media_frame::MediaFrame;
                return MediaFrame::transcript_image(
                    self.theme,
                    16.0 / 9.0,
                    width,
                    MediaFrame::unavailable(&self.theme, None),
                )
                .surface(editor_core::host::ImageSurface::Opaque)
                .build();
            }
            SystemNotice::UnsupportedInput => (
                "Artisan Editor couldn’t display an input request",
                "The request was declined automatically.".to_owned(),
                details,
            ),
            SystemNotice::ProviderWarning => {
                let (body, details) = match details {
                    Diagnostic::Inline(message)
                        if message.len() <= 180 && !message.contains(['\n', '{', '}', '\\']) =>
                    {
                        (message.trim().to_owned(), Diagnostic::Empty)
                    }
                    Diagnostic::Inline(_)
                    | Diagnostic::Paged
                    | Diagnostic::Redacted
                    | Diagnostic::Empty => (
                        "The provider reported a problem with this request.".to_owned(),
                        details,
                    ),
                };
                ("Provider warning", body, details)
            }
        };
        let summary = Summary {
            title: title.to_owned(),
            body: plain(body),
            color: self.theme.colors.amber.text,
            icon: AssetId::TABLER_ALERT_CIRCLE,
        };
        self.status_card(&item.id, Presentation::Card(summary), details, expanded)
    }

    fn status_card(
        &self,
        id: &ItemId,
        presentation: Presentation,
        diagnostic: Diagnostic<'_>,
        expanded: bool,
    ) -> Element {
        let theme = &self.theme;
        let (chevron, label) = if expanded {
            (AssetId::TABLER_CHEVRON_UP, "Hide details")
        } else {
            (AssetId::TABLER_CHEVRON_DOWN, "Show details")
        };
        let dispatch = Rc::clone(&self.dispatch);
        let target = id.clone();
        let details_button = (diagnostic != Diagnostic::Empty).then(|| {
            IconButton::new(
                format!("failure-details-{id}"),
                *theme,
                chevron,
                label,
                IconButtonSize::Sm,
                Finish::Plain,
            )
            .muted()
            .on_activate(move |_| {
                dispatch(Action::ToggleItem {
                    id: target.clone(),
                    expanded: !expanded,
                });
            })
            .build()
            .aria_expanded(expanded)
        });
        let details = expanded.then(|| self.failure_details(diagnostic)).flatten();
        match presentation {
            Presentation::Card(summary) => rimmed(
                theme,
                Space::S16,
                self.failure_summary(summary, details_button, details),
            ),
            Presentation::Inline(icon, label) => Container::column()
                .spaced(Space::S8)
                .child(self.event_label(icon, label, details_button))
                .children(details)
                .build(),
        }
        .style(Style::new().width(Length::Pct(100.0)))
        .aria_live(LiveRegion::Polite)
    }

    fn event_label(&self, glyph: AssetId, words: String, button: Option<Element>) -> Element {
        let theme = &self.theme;
        Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::CENTER))
            .child(IconSize::Md.glyph(glyph, theme.colors.text_muted.to_reference_paint()))
            .child(
                TextRole::Label
                    .text(theme, words)
                    .hsl_color(theme.colors.text_muted.to_reference_text_color())
                    .wrap(true)
                    .build(),
            )
            .children(button)
            .build()
    }

    fn failure_summary(
        &self,
        summary: Summary,
        details_button: Option<Element>,
        details: Option<Element>,
    ) -> Element {
        let description = phrases(&self.theme, &summary.body);
        self.notice_layout(
            summary.icon,
            summary.color,
            summary.title,
            std::iter::once(description).chain(details),
            details_button,
        )
    }

    fn notice_layout(
        &self,
        icon: AssetId,
        color: Oklch,
        title: String,
        content: impl IntoIterator<Item = Element>,
        trailing: Option<Element>,
    ) -> Element {
        let theme = &self.theme;
        let icon = IconSize::Md
            .glyph(icon, color.to_reference_paint())
            .style(Style::new().flex_shrink(0.0))
            .debug_selector("status-card-icon");
        let heading = TextRole::LabelStrong
            .text(theme, title)
            .hsl_color(theme.colors.text.to_reference_text_color())
            .wrap(true)
            .build();
        let lines = Container::column()
            .spaced(Space::S4)
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .min_width(Length::Pct(0.0)),
            )
            .child(heading)
            .children(content);
        Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::START))
            .child(icon)
            .child(lines.build())
            .children(trailing)
            .build()
    }

    fn failure_details(&self, diagnostic: Diagnostic<'_>) -> Option<Element> {
        let theme = &self.theme;
        let visible = match diagnostic {
            Diagnostic::Empty | Diagnostic::Paged => return None,
            Diagnostic::Inline(text) => text,
            Diagnostic::Redacted => "Details hidden because they may contain credentials.",
        };
        Some(super::super::wrapped(
            TextRole::Label
                .text(theme, visible.to_owned())
                .hsl_color(theme.colors.text.to_reference_text_color())
                .selectable(true),
        ))
    }
}
