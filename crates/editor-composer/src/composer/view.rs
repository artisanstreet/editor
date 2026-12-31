use std::rc::Rc;

use aqua_ui::{
    AlignItems, AlignSelf, JustifyContent,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use artisan_api::{ConfigBinding, ModelSpecification, OptionOrigin};
use editor_assets::AssetId;
use editor_ui::{
    kit::{
        Button, ButtonTone, Divider, Finish, IconButton, IconButtonSize, IconSize, Inset, KeySize,
        Lead, Space, Spaced, TextRole, Trigger, TriggerSize,
    },
    theme::ArtisanTheme,
};
mod answers;
mod dispatch;
mod host;
mod mentions;
mod model_menu;
mod model_options;
mod motion;
pub mod selection;
pub use motion::ModelUpdate;
mod popups;
mod project;
mod questionnaire;
mod queue;
mod surface;
mod switch_dialog;
#[cfg(not(target_arch = "wasm32"))]
mod voice;
pub use self::host::host_menu;
use self::host::host_tab;
pub(crate) use self::model_menu::model_menu;
use self::model_menu::{
    MODEL_EDGE_BOTTOM, MODEL_EDGE_TOP, axis_options, choose_axis_config, engine_icon,
};
pub use self::project::project_menu;
pub(crate) use self::project::project_tab;
pub use self::questionnaire::questionnaire;
pub use self::queue::{EDITOR as QUEUED_EDITOR, by_touch};

const MODEL_TRIGGER_WIDTH: f32 = 360.0;
const MENTION_DETAIL_WIDTH: f32 = 180.0;
const MENTION_ROWS_SHOWN: f32 = 9.0;
const PROJECT_MENU_WIDTH: f32 = 320.0;
const PROJECT_TAB_WIDTH: f32 = 240.0;
const PROJECT_ROWS_SHOWN: usize = 8;
const HOST_MENU_WIDTH: f32 = 280.0;
const HOST_TAB_WIDTH: f32 = 200.0;
const MENU_VIEWPORT_MARGIN: f32 = 32.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerAction {
    #[cfg(not(target_arch = "wasm32"))]
    Voice,
    Editor(editor_ui::text::mount::EditorEvent),
    DroppedPaths {
        paths: Vec<std::path::PathBuf>,
        instance: editor_core::HostInstance,
        generation: u64,
    },
    #[cfg(not(target_arch = "wasm32"))]
    ChooseFiles,
    #[cfg(not(target_arch = "wasm32"))]
    PickedPaths {
        paths: Vec<std::path::PathBuf>,
        instance: editor_core::HostInstance,
        generation: u64,
    },
    #[cfg(not(target_arch = "wasm32"))]
    FilePickerFailed {
        reason: String,
        instance: editor_core::HostInstance,
        generation: u64,
    },
    DroppedThread(editor_core::DraggedThread),
    TooltipHover {
        instance: editor_core::HostInstance,
        generation: u64,
        anchor: String,
        content: Option<super::picker::TooltipContent>,
        hovered: bool,
    },
    Send,
    Stash,
    Queue,
    RemoveQueued(artisan_api::ItemId),
    EditQueued(artisan_api::ItemId),
    SaveQueued(artisan_api::ItemId, super::queue::Focus),
    DiscardQueued(artisan_api::ItemId),
    QueueLifted,
    PlaceQueued(super::queue::Placement),
    NudgeQueued(artisan_api::ItemId, super::queue::Direction),
    Stop,
    Continue,
    ToggleModel,
    ToggleProject,
    ToggleHost,
    JumpEngine(artisan_api::EngineId),
    OpenEngineSettings(artisan_api::EngineId),
    ToggleModelGroup {
        engine: artisan_api::EngineId,
        name: String,
        open: bool,
    },
    SelectPane(Option<super::picker::Axis>),
    AxisPointer {
        axis: super::picker::Axis,
        index: usize,
    },
    AxisKey {
        axis: super::picker::Axis,
        key: super::picker::AxisKey,
    },
    ChooseAxis {
        target: super::model_hover::ModelTarget,
        axis: super::picker::Axis,
        index: usize,
    },
    HoverModel {
        target: super::model_hover::ModelTarget,
        hovered: bool,
    },
    ShowModelOptions(super::model_hover::ModelTarget),
    ClosePicker,
    DismissMentions,
    ResolveSwitch(super::model_switch::SwitchChoice),
    ChooseModel {
        engine: artisan_api::EngineId,
        id: String,
    },
    ChooseProject(artisan_api::ProjectId),
    NewProject,
    ChooseHost(editor_core::HostId),
    SelectMention(usize),
    HoverMention(usize, bool),
    RemoveImage(u64),
    OpenImage(u64),
    RetryImage(u64),
    RemoveFile(u64),
    RemoveUpload(u64),
    RetryDraft,
    RetryModelChoice,
    RetryThreadSettings,
    DismissNotice,
    CloseNote,
    ClearGoal,
    Unpark,
    DismissQuestionnaire,
    ActivateQuestionnaire(artisan_api::ItemId),
    ChooseQuestionOption {
        item: artisan_api::ItemId,
        question: String,
        step: usize,
        id: String,
        multi: bool,
    },
    ContinueQuestionnaire,
    RetryQuestionnaire,
    RetryQuestionPage,
    QuestionBack,
    OpenQuestionSource(artisan_api::ContentRef),
}

pub type Dispatch = Rc<dyn Fn(ComposerAction)>;

fn rows(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

pub(crate) const PROMPT_NAME: &str = "Message";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Send,
    Sending,
    InterruptSteer,
    Stop,
    Continue,
}

pub(super) const fn primary_icon(face: Primary) -> AssetId {
    match face {
        Primary::Stop => AssetId::TABLER_PLAYER_STOP_FILLED,
        Primary::Continue => AssetId::TABLER_PLAYER_PLAY_FILLED,
        Primary::Send | Primary::InterruptSteer => AssetId::TABLER_ARROW_UP,
        Primary::Sending => AssetId::TABLER_LOADER_2,
    }
}

pub(crate) fn primary(
    theme: &ArtisanTheme,
    face: Primary,
    swap: super::swap::PrimarySwap,
    now: web_time::Instant,
    disabled: bool,
    dispatch: Dispatch,
    beside: Vec<Element>,
) -> Element {
    let (label, id, action) = match face {
        Primary::Stop => ("Stop", "composer-stop", Some(ComposerAction::Stop)),
        Primary::Continue => (
            "Continue where it stopped",
            "composer-continue",
            Some(ComposerAction::Continue),
        ),
        Primary::Send => ("Send message", "composer-send", Some(ComposerAction::Send)),
        Primary::InterruptSteer => (
            "Interrupt and steer",
            "composer-send",
            Some(ComposerAction::Send),
        ),
        Primary::Sending => ("Sending message", "composer-send", None),
    };
    let content = super::swap::face(face, swap, now);
    let key = IconButton::new(
        id,
        *theme,
        primary_icon(face),
        label,
        IconButtonSize::Md,
        Finish::Plain,
    )
    .still();
    let button = match action {
        Some(action) => key
            .disabled(disabled)
            .on_activate(move |event| {
                dispatch(
                    if action == ComposerAction::Send && queue::shifted(&event) {
                        ComposerAction::Queue
                    } else {
                        action.clone()
                    },
                );
            })
            .build_with_glyph(content),
        None => key
            .build_with_glyph(content)
            .disabled(true)
            .focusable(false),
    };
    surface::action_card(
        theme,
        button.debug_selector(id),
        swap.solar_level(now),
        beside,
    )
}

fn frame(
    theme: &ArtisanTheme,
    nested: bool,
    content: Element,
    edges: &editor_ui::scroll_edge::InsetBands,
) -> Element {
    if nested {
        Container::column()
            .width(Length::Pct(100.0))
            .padded(surface::FACE_PADDING)
            .child(content)
            .children(edges.bands(surface::FACE_RADIUS))
            .build()
    } else {
        let surface = editor_ui::kit::Surface::Composer;
        let [top, bottom] = edges.bands(surface.radius_px());
        surface
            .build(theme, vec![content, top, bottom])
            .style(Style::new().width(Length::Pct(100.0)))
    }
}

fn place_tab(size: TriggerSize, width: f32, shrink: f32, control: Element) -> Element {
    let minimum = match size {
        TriggerSize::Compact => Length::Px(74.0),
        TriggerSize::Sm | TriggerSize::Md => Length::Pct(0.0),
    };
    Container::new()
        .style(
            Style::new()
                .min_width(minimum)
                .max_width(Length::Px(width))
                .flex_shrink(shrink),
        )
        .child(control)
        .build()
}

pub(crate) fn model_trigger(
    theme: &ArtisanTheme,
    config: Option<&artisan_api::EngineConfig>,
    model: Option<&artisan_api::Model>,
    customizations: &[artisan_api::ModelCustomization],
    fallback: &str,
    dispatch: Option<Dispatch>,
    detailed: bool,
) -> Element {
    selection_trigger(
        None,
        theme,
        config,
        model,
        customizations,
        fallback,
        dispatch,
        detailed,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "the one builder behind the composer trigger and the settings trigger"
)]
fn selection_trigger(
    settings_key: Option<&'static str>,
    theme: &ArtisanTheme,
    config: Option<&artisan_api::EngineConfig>,
    model: Option<&artisan_api::Model>,
    customizations: &[artisan_api::ModelCustomization],
    fallback: &str,
    dispatch: Option<Dispatch>,
    detailed: bool,
) -> Element {
    let migrated = model.and_then(|model| config.and_then(|config| model.migrate_config(config)));
    let config = migrated.as_ref().or(config);
    let name = config.map_or_else(
        || "No model".to_owned(),
        |config| {
            model.map_or_else(
                || config.model.clone().unwrap_or_else(|| fallback.to_owned()),
                |model| model.name.clone(),
            )
        },
    );
    let details = config
        .filter(|_| detailed)
        .map_or_default(|config| model_details(config, model, customizations));
    let mut trigger = Trigger::new(
        settings_key.unwrap_or("composer-model"),
        *theme,
        TriggerSize::Sm,
        name,
    );
    if !details.is_empty() {
        trigger = trigger.detail(details.join(" "));
    }
    if let Some(config) = config {
        trigger = trigger.lead(Lead::Glyph(engine_icon(theme, config.engine)));
    }
    let trigger = match dispatch {
        Some(dispatch) => {
            let trigger = trigger.on_activate(move || dispatch(ComposerAction::ToggleModel));
            if settings_key.is_some() {
                trigger.build_select()
            } else {
                trigger.build()
            }
        }
        None => trigger.build().disabled(true).focusable(false),
    };
    Container::new()
        .style(
            Style::new()
                .min_width(Length::Pct(0.0))
                .max_width(Length::Px(MODEL_TRIGGER_WIDTH)),
        )
        .child(trigger)
        .build()
}

fn customized_label(
    spec: Option<&ModelSpecification>,
    binding: impl FnOnce() -> ConfigBinding,
) -> Option<String> {
    let spec = spec?;
    let binding = binding();
    spec.controls
        .iter()
        .flat_map(|control| &control.choices)
        .find(|choice| {
            matches!(choice.origin, OptionOrigin::Customization(_)) && choice.binding == binding
        })
        .map(|choice| choice.label.clone())
}

fn model_details(
    config: &artisan_api::EngineConfig,
    model: Option<&artisan_api::Model>,
    customizations: &[artisan_api::ModelCustomization],
) -> Vec<String> {
    let spec = model
        .filter(|_| !customizations.is_empty())
        .map(|model| model.specification(config.engine, customizations));
    let spec = spec.as_ref();
    let context = model
        .and_then(|model| config.context_window_override().or(model.context_window))
        .map(|tokens| {
            customized_label(spec, || {
                ConfigBinding::Context(config.context_window_override())
            })
            .unwrap_or_else(|| artisan_api::token_label(tokens))
        });
    let compaction = config.compaction_window_override().map(|tokens| {
        let label = customized_label(spec, || ConfigBinding::Compaction(Some(tokens)))
            .unwrap_or_else(|| artisan_api::token_label(tokens));
        format!("{label} compact")
    });
    let effort = config
        .effort
        .as_ref()
        .or_else(|| {
            model.and_then(|model| {
                model
                    .default_effort
                    .as_ref()
                    .or_else(|| (model.efforts.len() == 1).then(|| &model.efforts[0]))
            })
        })
        .filter(|_| config.engine != artisan_api::EngineId::OpenCode)
        .map(|effort| {
            customized_label(spec, || ConfigBinding::Effort(Some(effort.clone())))
                .unwrap_or_else(|| config.engine.effort_label(effort))
        });
    let variant = model
        .and_then(|model| {
            model
                .variant_for(config.variant.as_deref())
                .and_then(|id| model.variants.iter().find(|variant| variant.id == id))
        })
        .map(|variant| {
            customized_label(spec, || ConfigBinding::Variant(Some(variant.id.clone())))
                .unwrap_or_else(|| {
                    artisan_api::ThinkingLevel::from_native(&variant.id)
                        .map_or_else(|| variant.label.clone(), |level| level.label().into())
                })
        });
    let speed = model
        .and_then(|model| {
            config.speed.as_ref().and_then(|id| {
                model
                    .speeds
                    .iter()
                    .find(|speed| &speed.id == id && !speed.default)
            })
        })
        .map(|speed| {
            customized_label(spec, || ConfigBinding::Speed(Some(speed.id.clone()))).unwrap_or_else(
                || {
                    artisan_api::SpeedLevel::from_native(&speed.id)
                        .map_or_else(|| speed.label.clone(), |level| level.label().into())
                },
            )
        });
    [context, compaction, effort, variant, speed]
        .into_iter()
        .flatten()
        .collect()
}

fn attach_button(theme: &ArtisanTheme, disabled: bool, open: impl Fn() + 'static) -> Element {
    IconButton::new(
        "composer-attach",
        *theme,
        AssetId::TABLER_PAPERCLIP,
        "Attach files",
        IconButtonSize::Md,
        Finish::Plain,
    )
    .muted()
    .disabled(disabled)
    .on_activate(move |_| open())
    .build()
}

fn stash_button(theme: &ArtisanTheme, solar: f32, disabled: bool, dispatch: Dispatch) -> Element {
    IconButton::new(
        "composer-stash",
        *theme,
        AssetId::TABLER_ARCHIVE,
        "Stash draft",
        IconButtonSize::Md,
        Finish::Plain,
    )
    .still()
    .disabled(disabled)
    .on_activate(move |_| dispatch(ComposerAction::Stash))
    .build_with_glyph(super::swap::tool_glyph(
        super::swap::Faces::at(solar),
        AssetId::TABLER_ARCHIVE,
    ))
    .debug_selector("composer-stash")
}

fn controls(primary: Element) -> Element {
    Container::new()
        .spaced(Space::S8)
        .style(
            Style::new()
                .min_height(Length::Px(KeySize::Md.edge()))
                .flex_shrink(0.0)
                .align(AlignItems::CENTER)
                .justify(JustifyContent::END),
        )
        .child(primary)
        .build()
        .with_key("composer-controls")
}

pub const MENTION_SCROLL: &str = "composer-mention-scroll";

pub(crate) struct CardParts {
    prompt: Element,
    edges: editor_ui::scroll_edge::InsetBands,
    prompt_alignment: AlignSelf,
    attach: Option<Element>,
    primary: Element,
    dictation: Option<Element>,
    queue: Option<Element>,
    questionnaires: Option<Element>,
    attachments: Option<Element>,
    mention_overlay: Option<Element>,
    thread_error: Option<Element>,
    draft_error: Option<Element>,
}

const TEXT_INSET: f32 = Inset::Menu.px() + Space::S8.px();
const PROMPT_PADDING_X: f32 = 8.0;
const PROMPT_GUTTER: f32 = TEXT_INSET - editor_ui::tab_card::TAB_CARD_PADDING_PX - PROMPT_PADDING_X;

#[expect(
    clippy::disallowed_methods,
    reason = "the extras inset only the sides and top, and the prompt gutter only the sides; the kit pads all four sides alike"
)]
pub(crate) fn composer_card(theme: &ArtisanTheme, nested: bool, parts: CardParts) -> Element {
    let inset = if nested { Inset::Frame.px() } else { 0.0 };
    let questionnaires = parts.questionnaires.map(|questionnaires| {
        Container::column()
            .width(Length::Pct(100.0))
            .child(questionnaires)
            .child(Divider::Rule.build(theme, inset))
            .build()
    });
    let extras: Vec<Element> = [
        parts.thread_error,
        parts.draft_error,
        questionnaires,
        parts.attachments,
        parts.dictation,
    ]
    .into_iter()
    .flatten()
    .collect();
    let extras = (!extras.is_empty()).then(|| {
        Container::column()
            .width(Length::Pct(100.0))
            .style(Style::new().padding_insets(aqua_core::Insets {
                left: inset,
                right: inset,
                top: inset,
                bottom: 0.0,
            }))
            .children(extras)
            .build()
            .with_key("composer-extras")
    });
    let gutter = if nested { PROMPT_GUTTER } else { 0.0 };
    let leading = if parts.attach.is_some() { 0.0 } else { gutter };
    let attach = parts.attach.map(|attach| {
        Container::row()
            .style(
                Style::new()
                    .margin(Length::Px(surface::ACTION_CARD_MARGIN))
                    .flex_shrink(0.0)
                    .align(AlignItems::CENTER),
            )
            .child(attach)
            .build()
            .with_key("composer-leading")
    });
    let writing = Container::new()
        .style(
            Style::new()
                .flex_grow(1.0)
                .flex_shrink(1.0)
                .width(Length::Px(0.0))
                .min_width(Length::Px(0.0))
                .wrap(true)
                .column_gap(Space::S8.px())
                .row_gap(0.0)
                .align(AlignItems::END)
                .justify(JustifyContent::END),
        )
        .child(
            Container::column()
                .style(
                    Style::new()
                        .align_self(parts.prompt_alignment)
                        .flex_grow(1.0)
                        .flex_shrink(1.0)
                        .min_width(Length::Pct(0.0))
                        .max_width(Length::Pct(100.0))
                        .padding_insets(aqua_core::Insets {
                            left: leading,
                            right: gutter,
                            top: 0.0,
                            bottom: 0.0,
                        }),
                )
                .child(parts.prompt.style(Style::new().width(Length::Auto)))
                .build(),
        )
        .child(controls(parts.primary))
        .build()
        .with_key("composer-writing");
    let entry = Container::row()
        .width(Length::Pct(100.0))
        .style(Style::new().align(AlignItems::END))
        .children(attach)
        .child(writing)
        .build()
        .with_key("composer-entry");
    let card = Container::column()
        .width(Length::Pct(100.0))
        .children(parts.queue)
        .children(extras)
        .child(entry)
        .children(parts.mention_overlay)
        .build();
    frame(theme, nested, card, &parts.edges).with_key("composer")
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum ComposerFailure<'a> {
    Draft { error: &'a editor_core::Problem },
    ModelChoice { error: &'a editor_core::Problem },
    Notice { message: &'a editor_core::Problem },
}

pub(crate) fn draft_error(
    theme: &ArtisanTheme,
    failure: ComposerFailure<'_>,
    dispatch: &Dispatch,
) -> Element {
    let choice = |key: &'static str, label: &'static str, action: ComposerAction| {
        let dispatch = Rc::clone(dispatch);
        Button::text(key, *theme, ButtonTone::Neutral, label)
            .on_activate(move |_| dispatch(action.clone()))
            .build()
    };
    let (problem, actions) = match failure {
        ComposerFailure::Draft { error } => (
            error,
            vec![choice(
                "draft-retry",
                "Try again",
                ComposerAction::RetryDraft,
            )],
        ),
        ComposerFailure::ModelChoice { error } => (
            error,
            vec![choice(
                "model-choice-retry",
                "Try again",
                ComposerAction::RetryModelChoice,
            )],
        ),
        ComposerFailure::Notice { message } => (
            message,
            vec![choice(
                "notice-dismiss",
                "Dismiss",
                ComposerAction::DismissNotice,
            )],
        ),
    };
    let notice = actions.into_iter().fold(
        editor_ui::kit::ProblemNotice::new("composer-problem", *theme, problem),
        editor_ui::kit::ProblemNotice::action,
    );
    Container::column()
        .padded(Space::S8)
        .child(notice.build())
        .build()
}

#[expect(
    clippy::too_many_lines,
    reason = "the goal label lays out its status glyph, ticker, budget and actions for every goal phase"
)]
pub(crate) fn goal_label(
    theme: &ArtisanTheme,
    frame: &super::goal_strip::GoalStripFrame,
    ticker: Element,
    dispatch: Dispatch,
) -> Element {
    use super::goal_strip::ComposerGoalState as State;
    use aqua_core::Transform2D;
    let goal = &frame.goal;
    let safety = matches!(
        goal.state,
        State::SafetyHolding | State::SafetyRerouted | State::SafetyRefused
    );
    let note = matches!(goal.state, State::Note | State::HeadsUp);
    let (icon, tone) = match goal.state {
        State::Blocked => (
            AssetId::TABLER_TARGET_ARROW,
            theme.colors.banner_warning.text,
        ),
        State::SafetyHolding | State::SafetyRerouted => (
            AssetId::TABLER_SHIELD_LOCK,
            theme.colors.banner_warning.text,
        ),
        State::SafetyRefused => (AssetId::TABLER_SHIELD_LOCK, theme.colors.banner_error.text),
        State::Parked => (AssetId::TABLER_RUN_SPRINT, theme.colors.banner_warning.text),
        State::Note => (
            AssetId::TABLER_BELL_EXCLAMATION,
            theme.colors.banner_info.text,
        ),
        State::HeadsUp => (
            AssetId::TABLER_BELL_EXCLAMATION,
            theme.colors.banner_warning.text,
        ),
        State::Active | State::Paused | State::UsageLimited | State::BudgetLimited => {
            (AssetId::TABLER_TARGET_ARROW, theme.colors.text_muted)
        }
    };
    let muted = theme.colors.text_muted.to_reference_text_color();
    let mut style = Style::new()
        .align(AlignItems::CENTER)
        .opacity(frame.label_opacity)
        .transform(Transform2D::translate(0.0, frame.label_offset));
    let blur = (frame.label_offset.abs() / 2.0).min(2.0);
    if blur > 0.0 {
        style = style.content_blur(blur);
    }
    let mut row = Container::new()
        .height(Length::Pct(100.0))
        .padded(Space::S6)
        .spaced(Space::S6)
        .style(style)
        .child(IconSize::Md.glyph(icon, tone.to_reference_paint()));
    if note {
        row = row.child(
            Container::new()
                .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0)))
                .child(ticker)
                .build(),
        );
    } else {
        let headline = if safety { tone } else { theme.colors.text };
        row = row.child(
            Container::new()
                .style(Style::new().min_width(Length::Pct(0.0)))
                .child(
                    TextRole::Label
                        .text(theme, goal.objective.clone())
                        .hsl_color(headline.to_reference_text_color())
                        .wrap(false)
                        .build(),
                )
                .build(),
        );
        if matches!(
            goal.state,
            State::Active | State::SafetyHolding | State::SafetyRerouted | State::SafetyRefused
        ) && let Some(detail) = &goal.detail
        {
            row = row.child(
                TextRole::Label
                    .text(theme, detail.clone())
                    .hsl_color(muted)
                    .wrap(false)
                    .build(),
            );
        }
        let status = match goal.state {
            State::Paused => Some(("Paused", theme.colors.banner_info.text)),
            State::Blocked => Some(("Blocked", theme.colors.banner_warning.text)),
            State::UsageLimited => Some(("Usage limit reached", theme.colors.banner_warning.text)),
            State::BudgetLimited => Some(("Budget spent", theme.colors.banner_warning.text)),
            State::Active
            | State::SafetyHolding
            | State::SafetyRerouted
            | State::SafetyRefused
            | State::Note
            | State::HeadsUp
            | State::Parked => None,
        };
        if let Some((text, tone)) = status {
            row = row.child(
                TextRole::Caption
                    .text(theme, text)
                    .hsl_color(tone.to_reference_text_color())
                    .wrap(false)
                    .build(),
            );
        }
        row = row.child(Container::new().style(Style::new().flex_grow(1.0)).build());
    }
    if !safety {
        let (id, label, action) = if note {
            (
                "composer-note-close",
                "Close note",
                ComposerAction::CloseNote,
            )
        } else if goal.state == State::Parked {
            (
                "composer-park-cancel",
                "Cancel the parked run",
                ComposerAction::Unpark,
            )
        } else {
            (
                "composer-goal-clear",
                "Clear goal",
                ComposerAction::ClearGoal,
            )
        };
        row = row.child(
            IconButton::new(
                id,
                *theme,
                AssetId::TABLER_X,
                label,
                IconButtonSize::Sm,
                Finish::Plain,
            )
            .muted()
            .on_activate(move |_| dispatch(action.clone()))
            .build(),
        );
    }
    row.build()
}

pub struct ComposerOwner {
    pub controller: Rc<std::cell::RefCell<super::controller::Composer>>,
    pub editor: editor_ui::text::mount::EditorController,
    pending_editor: editor_ui::text::mount::EditorController,
    dispatch: Dispatch,
    #[cfg(not(target_arch = "wasm32"))]
    voice: std::cell::RefCell<voice::Dictation>,
    #[cfg(target_arch = "wasm32")]
    browser_files: Option<super::browser_files::BrowserFiles>,
    answers: editor_core::delivery::Delivery<AnswerCompletion>,
    reduced_motion: bool,
    model_popup: Option<editor_ui::popover::AnimatedPickerHost>,
    options_popup: Option<popups::OptionsPopup>,
    choices_popup: Option<popups::ChoicesPopup>,
    passing: Rc<std::cell::Cell<bool>>,
    options_deferred: std::cell::Cell<bool>,
    model_hover: std::cell::RefCell<super::model_hover::ModelHover>,
    mention_popup: Option<editor_ui::popover::AnimatedPickerHost>,
    project_popup: Option<editor_ui::popover::AnimatedPickerHost>,
    host_popup: Option<editor_ui::popover::AnimatedPickerHost>,
    tab_geometry: Rc<std::cell::RefCell<editor_ui::tab_card::GeometryCache>>,
    strip_moving: std::cell::Cell<bool>,
    queue_landed: std::cell::Cell<bool>,
    note_ticker: std::cell::RefCell<editor_ui::marquee::Marquee>,
    primary_swap: std::cell::Cell<super::swap::PrimarySwap>,
    steer_hint: std::cell::Cell<super::steer_hint::SteerHint>,
    feedback_thread: std::cell::RefCell<Option<artisan_api::ThreadId>>,
    model_menu_serial: std::cell::Cell<u64>,
    prompt_edges: editor_ui::scroll_edge::ScrollEdges,
    model_scroll: std::cell::RefCell<super::model_list::ModelScroll>,
    model_layout: std::cell::RefCell<Option<(super::model_list::ListLayout, f32)>>,
    last_visible: std::cell::RefCell<ComposerVisible>,
    tooltip: std::cell::RefCell<super::picker::PickerTooltip>,
    switch_dialog: Option<(
        super::model_switch::SwitchPrompt,
        editor_ui::dialog::DialogHost,
    )>,
}

impl std::fmt::Debug for ComposerOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComposerOwner")
            .field("controller", &self.controller)
            .field("reduced_motion", &self.reduced_motion)
            .finish_non_exhaustive()
    }
}

struct AnswerCompletion {
    host: editor_core::HostId,
    instance: editor_core::HostInstance,
    generation: u64,
    attempt: u64,
    item: artisan_api::ItemId,
    result: Result<(), editor_core::client::CallError>,
}

#[derive(Clone, Debug)]
pub enum ComposerEffect {
    Stopping(editor_core::HostId, artisan_api::ThreadId),
    StopFailed(editor_core::HostId, artisan_api::ThreadId),
    OpenSent {
        host: editor_core::HostId,
        thread: artisan_api::ThreadId,
        replaced: Vec<artisan_api::ThreadId>,
    },
    EditorChanged,
    Stash,
    FocusEditor,
    FocusQueued,
    NewProject,
    OpenImage(u64),
    OpenQuestionSource(artisan_api::ContentRef),
    RetryQuestionPage,
    CloseNote,
    RetryThreadSettings,
    #[cfg(not(target_arch = "wasm32"))]
    ChooseFiles {
        instance: editor_core::HostInstance,
        generation: u64,
    },
}

#[derive(Debug)]
pub struct ComposerDrain {
    pub events: Vec<super::persistence::SessionEvent>,
    pub effects: Vec<ComposerEffect>,
    pub changed: bool,
}

#[derive(Debug)]
pub struct PickerTooltipPresentation {
    pub side: aqua_ui::overlay::Side,
    pub snap_to_window: bool,
}

pub struct PickerTooltipSurface {
    pub placement: editor_ui::hover_tooltip::TooltipPlacement,
    pub surface: Rc<dyn Fn(f32, bool) -> Element>,
}

impl std::fmt::Debug for PickerTooltipSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PickerTooltipSurface")
            .field("placement", &self.placement)
            .finish_non_exhaustive()
    }
}

type QuestionMark = (
    Option<artisan_api::ItemId>,
    usize,
    Vec<String>,
    Option<artisan_api::ItemId>,
    Option<editor_core::Problem>,
    Option<String>,
);

type AttachmentMark = (
    u64,
    super::attachment::State,
    Option<String>,
    bool,
    bool,
    Option<web_time::Instant>,
    bool,
);

type AttachmentsMark = (
    Vec<AttachmentMark>,
    Option<(u64, web_time::Instant)>,
    Option<editor_core::Problem>,
);

#[derive(PartialEq)]
struct ComposerRest {
    picker: super::picker::PickerState,
    mention: (Option<super::mentions::Trigger>, Vec<usize>, usize),
    question: QuestionMark,
    strip: super::goal_strip::StripState,
    config: Option<artisan_api::EngineConfig>,
    project: Option<artisan_api::ProjectId>,
    attachments: Option<AttachmentsMark>,
    files: Vec<(u64, std::path::PathBuf, bool)>,
    uploads: Vec<(u64, Option<editor_core::Problem>)>,
    file_shake: Option<(u64, web_time::Instant)>,
    notice: Option<editor_core::Problem>,
    refused: Option<super::controller::SendRefusal>,
    queue: super::queue::QueueVisible,
    session: Option<(Option<editor_core::Problem>, bool)>,
    cancelling: bool,
    continuing: bool,
}

#[derive(PartialEq)]
struct ComposerVisible {
    rest: ComposerRest,
    editor: EditorVisible,
}

impl ComposerVisible {
    fn same_chrome(&self, other: &Self) -> bool {
        self.rest == other.rest && self.editor.same_chrome(&other.editor)
    }
}

#[derive(Clone, PartialEq)]
struct EditorVisible {
    text: String,
    selection: std::ops::Range<usize>,
    reversed: bool,
    marked: Option<std::ops::Range<usize>>,
    disabled: bool,
    limit_notice: bool,
    suggestion: Option<String>,
    tokens: Vec<editor_ui::text::editor::StyledToken>,
}

impl EditorVisible {
    fn capture(editor: &editor_ui::text::editor::Editor) -> Self {
        Self {
            text: editor.text().to_owned(),
            selection: editor.selection(),
            reversed: editor.selection_reversed(),
            marked: editor.marked_range(),
            disabled: editor.is_disabled(),
            limit_notice: editor.limit_notice(),
            suggestion: editor.shown_suggestion().map(str::to_owned),
            tokens: editor.styled_tokens(),
        }
    }

    fn same_chrome(&self, other: &Self) -> bool {
        self.text.is_empty() == other.text.is_empty()
            && self.text.trim().is_empty() == other.text.trim().is_empty()
            && self.disabled == other.disabled
            && self.limit_notice == other.limit_notice
            && self.suggestion == other.suggestion
            && self.tokens == other.tokens
    }
}

impl ComposerVisible {
    fn capture(composer: &super::controller::Composer) -> Self {
        let editor = composer.editor.borrow();
        Self {
            rest: ComposerRest::capture(composer),
            editor: EditorVisible::capture(&editor),
        }
    }
}

impl ComposerRest {
    fn capture(composer: &super::controller::Composer) -> Self {
        let now = web_time::Instant::now();
        let mut picker = composer.picker.clone();
        picker.axis_cursor = picker
            .axis_cursor
            .filter(|cursor| matches!(cursor, super::picker::AxisCursor::Keys(_)));
        Self {
            picker,
            mention: (
                composer.mentions.current.clone(),
                composer.mentions.rows.clone(),
                composer.mentions.highlighted,
            ),
            question: (
                composer
                    .questionnaire
                    .active()
                    .map(|entry| entry.item.clone()),
                composer.questionnaire.step,
                composer.questionnaire.ticked.clone(),
                composer.questionnaire.sending.clone(),
                composer.questionnaire.error.clone(),
                composer.questionnaire.aside_text().map(str::to_owned),
            ),
            strip: composer.strip.clone(),
            config: composer.config.clone(),
            project: composer.project.clone(),
            attachments: composer.attachments.as_ref().map(|attachments| {
                (
                    attachments
                        .items
                        .iter()
                        .map(|item| {
                            (
                                item.key,
                                item.state.clone(),
                                item.preview_error.clone(),
                                item.shown,
                                item.preview.is_some(),
                                item.revealed,
                                item.waiting(now),
                            )
                        })
                        .collect(),
                    attachments.shake,
                    attachments.notice.clone(),
                )
            }),
            files: composer
                .files
                .iter()
                .map(|file| (file.key, file.path.as_path().to_path_buf(), file.folder))
                .collect(),
            uploads: composer
                .draft()
                .into_iter()
                .flat_map(|draft| composer.uploads.shown(draft))
                .map(|upload| (upload.key, upload.problem().cloned()))
                .collect(),
            file_shake: composer.file_shake,
            notice: composer.notice.clone(),
            refused: composer.refused,
            queue: composer.queue.visible(),
            session: composer
                .session
                .as_ref()
                .map(|session| session.read(|state| (state.error(), state.sending()))),
            cancelling: composer.cancelling,
            continuing: composer.continuing,
        }
    }
}

impl ComposerOwner {
    pub fn new(
        core: &editor_core::Core,
        sessions: &mut super::persistence::DraftSessions,
        target: super::controller::ComposerTarget,
        dispatch: Dispatch,
    ) -> Self {
        let controller = Rc::new(std::cell::RefCell::new(super::controller::Composer::new(
            core, sessions, target,
        )));
        let send = Rc::clone(&dispatch);
        let editor = controller
            .borrow()
            .mount_editor(move |event| send(ComposerAction::Editor(event)));
        let mut pending =
            editor_ui::text::editor::Editor::new("", editor_ui::text::editor::Mode::Prompt);
        pending.set_disabled(true);
        let last_visible = ComposerVisible::capture(&controller.borrow());
        Self {
            controller,
            editor,
            pending_editor: editor_ui::text::mount::EditorController::new(pending, |_| {}),
            dispatch,
            #[cfg(not(target_arch = "wasm32"))]
            voice: std::cell::RefCell::new(voice::Dictation::for_core(core)),
            #[cfg(target_arch = "wasm32")]
            browser_files: super::browser_files::BrowserFiles::install()
                .inspect_err(web_sys::console::warn_1)
                .ok(),
            answers: editor_core::delivery::Delivery::new(
                std::num::NonZeroUsize::new(16)
                    .expect("invariant: the answer delivery capacity is non-zero"),
            ),
            reduced_motion: false,
            model_popup: None,
            options_popup: None,
            choices_popup: None,
            passing: Rc::default(),
            options_deferred: std::cell::Cell::new(false),
            model_hover: std::cell::RefCell::default(),
            mention_popup: None,
            project_popup: None,
            host_popup: None,
            tab_geometry: Rc::new(std::cell::RefCell::new(
                editor_ui::tab_card::GeometryCache::default(),
            )),
            strip_moving: std::cell::Cell::new(false),
            queue_landed: std::cell::Cell::new(false),
            note_ticker: std::cell::RefCell::new(editor_ui::marquee::Marquee::new(
                "composer-note-ticker",
                "",
            )),
            primary_swap: std::cell::Cell::new(super::swap::PrimarySwap::default()),
            steer_hint: std::cell::Cell::default(),
            feedback_thread: std::cell::RefCell::new(None),
            model_menu_serial: std::cell::Cell::new(0),
            prompt_edges: editor_ui::scroll_edge::ScrollEdges::default(),
            model_scroll: std::cell::RefCell::default(),
            model_layout: std::cell::RefCell::default(),
            last_visible: std::cell::RefCell::new(last_visible),
            tooltip: std::cell::RefCell::new(super::picker::PickerTooltip::default()),
            switch_dialog: None,
        }
    }

    pub fn set_target(
        &self,
        core: &editor_core::Core,
        sessions: &mut super::persistence::DraftSessions,
        target: super::controller::ComposerTarget,
    ) {
        let changed = {
            let controller = self.controller.borrow();
            controller.target != target
                || core
                    .host(target.host())
                    .map(editor_core::HostData::instance)
                    != controller.host_instance()
        };
        if changed {
            self.controller.borrow_mut().save_open_queued(core);
            #[cfg(not(target_arch = "wasm32"))]
            self.voice.replace(voice::Dictation::for_core(core));
            let follows_send = matches!(
                &target,
                super::controller::ComposerTarget::Thread { host, thread }
                    if self.controller.borrow().target.host() == host
                        && self.controller.borrow().host_instance() == core.host(host).map(editor_core::HostData::instance)
                        && self.feedback_thread.borrow().as_ref() == Some(thread)
            );
            if !follows_send {
                self.primary_swap.set(super::swap::PrimarySwap::default());
                self.feedback_thread.borrow_mut().take();
            }
            self.steer_hint.take();
            self.tooltip.borrow_mut().clear();
            self.model_hover.borrow_mut().close();
            *self.tab_geometry.borrow_mut() = editor_ui::tab_card::GeometryCache::default();
            self.strip_moving.set(false);
            *self.note_ticker.borrow_mut() =
                editor_ui::marquee::Marquee::new("composer-note-ticker", "");
        }
        self.controller
            .borrow_mut()
            .set_target(core, sessions, target);
        *self.last_visible.borrow_mut() = ComposerVisible::capture(&self.controller.borrow());
    }

    pub fn stash(
        &self,
        core: &editor_core::Core,
        sessions: &mut super::persistence::DraftSessions,
    ) -> bool {
        self.controller.borrow_mut().stash(core, sessions)
    }

    pub fn reopen(
        &self,
        core: &editor_core::Core,
        sessions: &mut super::persistence::DraftSessions,
    ) {
        self.controller.borrow_mut().reopen(core, sessions);
    }

    pub fn refresh_mentions(&self, host: &editor_core::HostData, theme: &ArtisanTheme) {
        let tokenizer = {
            let mut controller = self.controller.borrow_mut();
            controller.refresh_mentions(host);
            controller
                .mentions
                .tokenizer(theme, controller.live_thumbnails())
        };
        self.editor.set_tokenizer(Some(tokenizer));
    }

    #[must_use]
    pub fn wants_skill_catalog(&self) -> bool {
        self.controller
            .borrow()
            .editor
            .borrow()
            .text()
            .split_whitespace()
            .any(|word| word.starts_with('$'))
    }

    #[must_use]
    pub fn wants_engine_commands(&self) -> bool {
        self.controller
            .borrow()
            .editor
            .borrow()
            .text()
            .trim_start()
            .starts_with('/')
    }

    #[must_use]
    pub fn effective_config(
        &self,
        host: &editor_core::HostData,
    ) -> Option<artisan_api::EngineConfig> {
        self.controller.borrow().effective_config(host)
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
    }
}

fn attachment_problem(image: &super::attachment::Attachment) -> Option<editor_core::Problem> {
    image
        .state
        .failure()
        .map(|reason| {
            editor_core::Problem::detailed(format!("Couldn't attach {}.", image.name), reason)
        })
        .or_else(|| {
            image.preview_error.as_ref().map(|reason| {
                editor_core::Problem::detailed(
                    format!("Couldn't show a preview of {}.", image.name),
                    reason.clone(),
                )
            })
        })
}

fn upload_tile(
    theme: &ArtisanTheme,
    upload: &super::file_upload::FileUpload,
    editable: bool,
    reduced_motion: bool,
    dispatch: &Dispatch,
) -> Element {
    use editor_ui::attachment_tile::{AttachmentTile, Readiness};
    let key = upload.key;
    let remove = Rc::clone(dispatch);
    let problem = upload.problem();
    AttachmentTile::new(
        format!("composer-upload-{key}"),
        *theme,
        upload.name.clone(),
    )
    .file(AssetId::TABLER_FILE_TEXT)
    .readiness(if problem.is_none() {
        Readiness::Waiting
    } else {
        Readiness::Ready
    })
    .error(problem.cloned())
    .reduced_motion(reduced_motion)
    .removable(editable)
    .on_remove(move || remove(ComposerAction::RemoveUpload(key)))
    .build()
}

fn image_tile(
    theme: &ArtisanTheme,
    images: &super::attachment::Attachments,
    image: &super::attachment::Attachment,
    editable: bool,
    now: web_time::Instant,
    reduced_motion: bool,
    dispatch: &Dispatch,
) -> Element {
    use editor_ui::attachment_tile::{AttachmentTile, Readiness};
    let key = image.key;
    let remove = Rc::clone(dispatch);
    let open = Rc::clone(dispatch);
    let mut tile = AttachmentTile::new(
        format!("composer-attachment-{key}"),
        *theme,
        image.name.clone(),
    )
    .preview(
        image.preview.clone(),
        image
            .revealed
            .map(|instant| now.saturating_duration_since(instant)),
    )
    .readiness(if image.waiting(now) {
        Readiness::Waiting
    } else if image.preparing() {
        Readiness::Preparing
    } else {
        Readiness::Ready
    })
    .error(attachment_problem(image))
    .shaking(
        images
            .shake
            .filter(|(shaken, _)| *shaken == key)
            .map(|(_, instant)| now.saturating_duration_since(instant)),
    )
    .reduced_motion(reduced_motion)
    .removable(editable)
    .on_remove(move || remove(ComposerAction::RemoveImage(key)))
    .on_activate(move || open(ComposerAction::OpenImage(key)));
    if image.preview_error.is_some() {
        let retry = Rc::clone(dispatch);
        tile = tile.on_retry(move || retry(ComposerAction::RetryImage(key)));
    }
    tile.build()
}

pub fn attachments(
    theme: &ArtisanTheme,
    controller: &super::controller::Composer,
    now: web_time::Instant,
    reduced_motion: bool,
    dispatch: &Dispatch,
) -> Option<Element> {
    use editor_ui::attachment_tile::AttachmentTile;
    if controller.questionnaire.writing_answer() {
        return None;
    }
    let images = controller.attachments.as_ref();
    if images.is_none_or(|images| images.items.iter().all(|image| !image.shown))
        && !controller.has_files()
    {
        return None;
    }
    let editable = controller
        .session
        .as_ref()
        .is_some_and(|session| session.read(|state| !state.sending()));
    let mut row = Container::new()
        .padded(Space::S4)
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER));
    if let Some(images) = images {
        for image in images.items.iter().filter(|image| image.shown) {
            row = row.child(image_tile(
                theme,
                images,
                image,
                editable,
                now,
                reduced_motion,
                dispatch,
            ));
        }
    }
    for file in &controller.files {
        let key = file.key;
        let name = file.path.name().to_owned();
        let glyph = if file.folder {
            AssetId::TABLER_FOLDER
        } else {
            AssetId::TABLER_FILE_TEXT
        };
        let remove = Rc::clone(dispatch);
        row = row.child(
            AttachmentTile::new(format!("composer-file-{key}"), *theme, name)
                .file(glyph)
                .shaking(
                    controller
                        .file_shake
                        .filter(|(shaken, _)| *shaken == key)
                        .map(|(_, instant)| now.saturating_duration_since(instant)),
                )
                .reduced_motion(reduced_motion)
                .removable(editable)
                .on_remove(move || remove(ComposerAction::RemoveFile(key)))
                .build(),
        );
    }
    for upload in controller
        .draft()
        .into_iter()
        .flat_map(|draft| controller.uploads.shown(draft))
    {
        row = row.child(upload_tile(
            theme,
            upload,
            editable,
            reduced_motion,
            dispatch,
        ));
    }
    Some(
        Scroll::new()
            .width(Length::Pct(100.0))
            .child(row.build())
            .build()
            .with_key("composer-attachments"),
    )
}

pub const PROJECT_ACTIONS: &str = "composer-project-actions";
pub const PROJECT_SCROLL: &str = "composer-project-scroll";
pub const HOST_SCROLL: &str = "composer-host-scroll";

fn visible_rows(theme: &ArtisanTheme, available: f32) -> f32 {
    let row = editor_ui::kit::Row::MenuItem.height(theme);
    (available / row).floor().max(1.0) * row
}

const PROMPT_SCROLL: &str = "composer-prompt-scroll";
const PROMPT_EDGE_TOP: &str = "composer-prompt-edge-top";
const PROMPT_EDGE_BOTTOM: &str = "composer-prompt-edge-bottom";
const PROJECT_EDGE_TOP: &str = "composer-project-edge-top";
const PROJECT_EDGE_BOTTOM: &str = "composer-project-edge-bottom";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKind {
    Model,
    Project,
    Host,
    Mentions,
}
#[derive(Clone, Copy, Debug)]
pub struct PopupLayout {
    kind: PopupKind,
    placement: aqua_ui::overlay::Placement,
}

impl PopupKind {
    #[must_use]
    pub fn above(self) -> PopupLayout {
        PopupLayout {
            kind: self,
            placement: editor_ui::popover::above(Space::S8.px()),
        }
    }

    #[must_use]
    pub fn fit(
        self,
        theme: &ArtisanTheme,
        area: aqua_core::Rect,
        anchor: aqua_core::Rect,
    ) -> (PopupLayout, aqua_core::Size) {
        let mut layout = self.above();
        let minimum = match self {
            Self::Model => model_menu::preferred_minimum(theme),
            Self::Project => project::minimum_height(theme),
            Self::Host => host::minimum_height(theme),
            Self::Mentions => mentions::minimum_height(theme),
        };
        let reserved = layout.placement.margin + layout.placement.gap;
        let above = (anchor.y - area.y - reserved).max(0.0);
        let below = (area.bottom() - anchor.bottom() - reserved).max(0.0);
        let height = if above < minimum && below > above {
            layout.placement.preferred = aqua_ui::overlay::Side::Below;
            below
        } else {
            above
        };
        (layout, aqua_core::Size::new(area.w, height))
    }
}

pub(crate) struct ModelMenuFrame {
    alternate: Vec<super::model_hover::ModelTarget>,
    scroll: f32,
    list_height: f32,
    spied: Option<artisan_api::EngineId>,
    opened: Option<super::model_hover::ModelTarget>,
    passing: Rc<std::cell::Cell<bool>>,
    reduced_motion: bool,
}

#[cfg(test)]
#[path = "../../tests/composer/view.rs"]
mod tests;
