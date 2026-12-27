use super::super::swap::{Faces, POLAR_FACE, SOLAR_FACE};
use super::{
    CardParts, ComposerAction, ComposerFailure, ComposerOwner, ModelMenuFrame, PROMPT_NAME,
    Primary, composer_card, draft_error, goal_label, host_tab, model_menu, model_options,
    model_trigger, primary, project_tab, queue,
};
use crate::composer::controller::ComposerTarget;
use crate::composer::model_hover::ModelTarget;
use aqua_core::Role;
use aqua_ui::{
    AlignItems, AlignSelf,
    element::{Canvas, Container, Element},
    style::{Length, Style},
};
use editor_ui::{
    carved::Carve,
    chrome::card::{Surfaces, polar_face, solar_face},
    form::Form,
    kit::{Radius, Space, Spaced, TextRole, surface::Depth},
    tab_card::{GeometryCache, TAB_CARD_PADDING_PX, TAB_CARD_TAB_HEIGHT_PX, TabCard, TabCardStrip},
    text::editor::ShiftEnter,
    theme::{ArtisanTheme, Oklch},
};
use std::{cell::RefCell, rc::Rc};

const ACTION_CARD_RADIUS: f32 = Radius::Field.px();
pub(super) const FACE_PADDING: Space = Space::S2;
pub(super) const ACTION_CARD_MARGIN: f32 = 3.0;
pub(super) const FACE_RADIUS: f32 = ACTION_CARD_RADIUS + ACTION_CARD_MARGIN + FACE_PADDING.px();
const SHELL_RADIUS: f32 = FACE_RADIUS + TAB_CARD_PADDING_PX;

#[expect(
    clippy::disallowed_methods,
    reason = "clip button feedback to the same radius as the action card faces"
)]
pub(super) fn action_card(
    theme: &ArtisanTheme,
    send: Element,
    solar: f32,
    beside: Vec<Element>,
) -> Element {
    let faces = Faces::at(solar);
    let background = |paint: fn(aqua_core::Rect, f32, f32) -> aqua_core::DisplayItem,
                      opacity: f32,
                      key: &'static str| {
        Canvas::new()
            .style(
                Style::new()
                    .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .opacity(opacity),
            )
            .on_paint(move |bounds| vec![paint(bounds, 0.0, ACTION_CARD_RADIUS)])
            .build()
            .exclude_from_hit_testing()
            .with_key(key)
    };
    let buttons = Container::row()
        .spaced(Space::S4)
        .style(
            Style::new()
                .radius(Length::Px(ACTION_CARD_RADIUS))
                .clip(true),
        )
        .children(beside)
        .child(send)
        .build();
    Container::new()
        .style(
            Style::new()
                .margin(Length::Px(ACTION_CARD_MARGIN))
                .flex_shrink(0.0),
        )
        .child(background(polar_face, faces.polar, POLAR_FACE))
        .child(background(solar_face, faces.solar, SOLAR_FACE))
        .child(buttons)
        .child(Carve::of(theme).outline().layer(ACTION_CARD_RADIUS))
        .build()
        .role(Role::Group)
        .aria_label("Composer actions")
}

fn composer_shell(
    theme: &ArtisanTheme,
    geometry: Rc<RefCell<GeometryCache>>,
    model: Element,
    places: Vec<Element>,
    body: Element,
    strip: Option<TabCardStrip>,
    outer_fill: Option<Oklch>,
) -> Element {
    let text_card = text_face(theme, body);
    tabbed_card(theme, model, places, text_card, strip).build_with_fill(
        *theme,
        geometry,
        outer_fill,
        SHELL_RADIUS,
    )
}

#[expect(
    clippy::disallowed_methods,
    reason = "the text card's radius is concentric with the action card inside the tab card, which no kit radius token covers"
)]
fn text_face(theme: &ArtisanTheme, body: Element) -> Element {
    let surfaces = Surfaces::of(theme);
    Container::column()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .radius(Length::Px(FACE_RADIUS))
                .background_paint(Depth::Recessed.paint(theme, surfaces.inner)),
        )
        .child(body)
        .child(Carve::of(theme).outline().layer(FACE_RADIUS))
        .build()
}

fn tabbed_card(
    theme: &ArtisanTheme,
    model: Element,
    places: Vec<Element>,
    body: Element,
    strip: Option<TabCardStrip>,
) -> TabCard {
    let tab = Container::new()
        .height(TAB_CARD_TAB_HEIGHT_PX)
        .spaced(if theme.form == Form::Narrow {
            Space::S4
        } else {
            Space::S16
        })
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Px(0.0)),
        )
        .child(model)
        .children(places)
        .build();
    TabCard {
        id: "composer-tab-card".into(),
        tab,
        body,
        strip,
    }
}

impl ComposerOwner {
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the shell's menu hosts match on image asset failures from every menu builder, and this one bakes none now"
    )]
    pub fn model_menu(
        &self,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        viewport: aqua_core::Size,
        kept_scroll: f32,
        _assets: &aqua::images::ImageAssets,
        now: web_time::Instant,
    ) -> Result<Element, aqua::images::ImageAssetError> {
        use super::super::model_list::ListLayout;
        let controller = self.controller.borrow();
        let picker = &controller.picker;
        let current = controller.effective_config(host);
        let engines = super::super::picker::offered_engines(host);
        let layout = ListLayout::new(theme, &picker.models);
        let opening = self.model_menu_serial.replace(picker.open_serial) != picker.open_serial;
        if opening {
            self.model_hover.borrow_mut().close();
        }
        let list_height = model_menu::list_height(viewport.h);
        let max = layout.max_scroll(list_height);
        let mut scrolling = self.model_scroll.borrow_mut();
        let kept = if opening {
            let centred = current
                .as_ref()
                .and_then(|config| {
                    layout.centred(
                        &picker.models,
                        config.engine,
                        config.model.as_deref()?,
                        list_height,
                    )
                })
                .unwrap_or(0.0);
            scrolling.open(centred);
            centred
        } else {
            kept_scroll
        };
        let scroll = scrolling.offset(kept, max, now, self.reduced_motion);
        if opening && scroll > 0.0 {
            picker.model_edges.restore(editor_ui::scroll_edge::Hidden {
                above: scroll,
                below: max - scroll,
            });
        }
        let spied = scrolling
            .target()
            .or_else(|| layout.spied(&picker.models, scroll, list_height))
            .filter(|engine| engines.iter().any(|status| status.engine == *engine));
        drop(scrolling);
        *self.model_layout.borrow_mut() = Some((layout, list_height));
        Ok(model_menu(
            theme,
            host,
            picker,
            current.as_ref(),
            viewport,
            &ModelMenuFrame {
                alternate: Vec::new(),
                scroll,
                shortfall: model_menu::shortfall(viewport.h),
                spied,
                opened: self.model_hover.borrow().shown().cloned(),
                passing: Rc::clone(&self.passing),
                reduced_motion: self.reduced_motion,
            },
            (host.instance(), controller.generation()),
            &self.dispatch,
        ))
    }

    fn opened_model<T>(
        &self,
        host: &editor_core::HostData,
        view: impl FnOnce(
            &super::super::picker::PickerState,
            &ModelTarget,
            &artisan_api::EngineConfig,
            &artisan_api::Model,
        ) -> Option<T>,
    ) -> Option<(ModelTarget, T)> {
        use super::super::picker::{ModelRow, configured_model};
        let target = self.model_hover.borrow().shown().cloned()?;
        let controller = self.controller.borrow();
        let picker = &controller.picker;
        picker.models.iter().find(
            |row| matches!(row, ModelRow::Model { engine, id, .. } if target.is(*engine, id)),
        )?;
        let current = controller.effective_config(host);
        let config = picker.model_config(host, current, target.engine, &target.id)?;
        let model = configured_model(host, &config)?;
        let content = view(picker, &target, &config, model)?;
        Some((target, content))
    }

    pub fn model_options(
        &self,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        viewport: aqua_core::Size,
    ) -> Option<(ModelTarget, Element)> {
        self.opened_model(host, |picker, _, config, model| {
            model_options::model_options(
                theme,
                picker,
                config,
                model,
                &model_options::tunings(picker, config, model),
                viewport,
                &self.dispatch,
            )
        })
    }

    pub(super) fn model_choices(
        &self,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        viewport: aqua_core::Size,
    ) -> Option<(crate::composer::picker::Axis, Element)> {
        let (_, choices) = self.opened_model(host, |picker, target, config, model| {
            let axis = picker.axis?;
            let tuning = model_options::tunings(picker, config, model)
                .into_iter()
                .find(|tuning| tuning.axis == axis)?;
            let menu = model_options::choices(theme, target, &tuning, viewport, &self.dispatch);
            Some((axis, menu))
        })?;
        Some(choices)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the composer surface is placed by the workspace with its theme, frame clock, viewport and live question state"
    )]
    pub fn surface(
        &self,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        hosts: &[crate::composer::hosts::HostChoice],
        placeholder: &str,
        questionnaires: Option<Element>,
        attachments: Option<Element>,
        mention_overlay: Option<Element>,
        thread_error: Option<Element>,
        now: web_time::Instant,
    ) -> Element {
        let suggestion = {
            let composer = self.controller.borrow();
            match &composer.target {
                ComposerTarget::Thread { thread, .. }
                    if composer.matches_host(host)
                        && !composer.questionnaire.writing_answer()
                        && !host.is_working(thread) =>
                {
                    host.suggestion(thread).map(str::to_owned)
                }
                ComposerTarget::Thread { .. } | ComposerTarget::NewThread { .. } => None,
            }
        };
        self.editor.set_suggestion(suggestion);
        self.editor.state().borrow_mut().set_shift_enter(
            if self.controller.borrow().can_queue(host) {
                ShiftEnter::Submit
            } else {
                ShiftEnter::Newline
            },
        );
        let card = self.card(
            theme,
            host,
            true,
            placeholder,
            questionnaires,
            attachments,
            mention_overlay,
            thread_error,
        );
        if host.switch(editor_core::HostSwitch::Daemon) {
            return text_face(theme, card);
        }
        let (model, places, strip) = {
            let mut controller = self.controller.borrow_mut();
            let project = match &controller.target {
                ComposerTarget::NewThread { .. } => {
                    project_tab(theme, &controller, host, Rc::clone(&self.dispatch))
                }
                ComposerTarget::Thread { .. } => None,
            };
            let machine = host_tab(theme, &controller, hosts, Rc::clone(&self.dispatch));
            let model = self.model(theme, &controller, host);
            let strip = if let Some(frame) = controller.strip.motion.frame(now, self.reduced_motion)
            {
                self.strip_moving.set(frame.moving);
                let mut ticker = self.note_ticker.borrow_mut();
                ticker.set_text(frame.goal.objective.clone());
                let content = goal_label(
                    theme,
                    &frame,
                    Container::new()
                        .style(TextRole::Label.inherit(theme))
                        .child(ticker.build(TextRole::Label.line_px(theme)))
                        .build(),
                    Rc::clone(&self.dispatch),
                );
                Some(TabCardStrip {
                    reveal: frame.reveal,
                    content,
                })
            } else {
                self.strip_moving.set(false);
                None
            };
            (model, project.into_iter().chain(machine).collect(), strip)
        };
        composer_shell(
            theme,
            Rc::clone(&self.tab_geometry),
            model,
            places,
            card,
            strip,
            Some(Surfaces::of(theme).bg),
        )
    }

    fn model(
        &self,
        theme: &ArtisanTheme,
        controller: &super::super::controller::Composer,
        host: &editor_core::HostData,
    ) -> Element {
        let config = controller.effective_config(host);
        let model = config.as_ref().and_then(|config| {
            host.engines.get(&config.engine).and_then(|status| {
                status
                    .models
                    .iter()
                    .find(|model| Some(&model.id) == config.model.as_ref())
            })
        });
        let fallback = match &controller.target {
            ComposerTarget::NewThread { .. } => host
                .settings
                .default_engine_config()
                .filter(|selected| {
                    config
                        .as_ref()
                        .is_some_and(|config| config.engine == selected.engine)
                })
                .map_or("No model", |selected| selected.engine.display_name()),
            ComposerTarget::Thread { .. } => "No model",
        };
        model_trigger(
            theme,
            config.as_ref(),
            model,
            host.settings.model_customizations(),
            fallback,
            Some(Rc::clone(&self.dispatch)),
            match &controller.target {
                ComposerTarget::NewThread { .. } => theme.form != Form::Narrow,
                ComposerTarget::Thread { .. } => true,
            },
        )
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "the composer card is placed by the workspace with its theme, frame clock, viewport and live question state; the card assembles the strip, prompt, attachments, toolbar and failure callouts in order"
    )]
    pub fn card(
        &self,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        nested: bool,
        placeholder: &str,
        questionnaires: Option<Element>,
        attachments: Option<Element>,
        mention_overlay: Option<Element>,
        thread_error: Option<Element>,
    ) -> Element {
        let controller = self.controller.borrow();
        let (face, disabled) = controller.primary(host);
        #[cfg(not(target_arch = "wasm32"))]
        let (voice, dictation, disabled) = self.voice_controls(theme, &controller, face, disabled);
        #[cfg(target_arch = "wasm32")]
        let (voice, dictation) = (None, None);
        let now = web_time::Instant::now();
        let mut swap = self.primary_swap.get();
        let face = swap.observe(face, now, self.reduced_motion);
        self.primary_swap.set(swap);
        let instance = controller.host_instance();
        let generation = controller.generation();
        let host_id = controller.target.host().clone();
        let dispatch = Rc::clone(&self.dispatch);
        let refused = controller
            .refused
            .map(|refusal| editor_core::Problem::new(refusal.to_string()));
        let draft_error = controller
            .session
            .as_ref()
            .and_then(|session| {
                session.read(|state| state.error().map(|error| (error, state.conflict())))
            })
            .map(|(error, conflict)| {
                draft_error(
                    theme,
                    ComposerFailure::Draft {
                        error: &error,
                        conflict,
                    },
                    &self.dispatch,
                )
            })
            .or_else(|| {
                host.preference_failure().map(|error| {
                    draft_error(
                        theme,
                        ComposerFailure::ModelChoice { error },
                        &self.dispatch,
                    )
                })
            })
            .or_else(|| {
                refused
                    .as_ref()
                    .or(controller.notice.as_ref())
                    .or_else(|| {
                        controller
                            .attachments
                            .as_ref()
                            .and_then(|attachments| attachments.notice.as_ref())
                    })
                    .map(|message| {
                        draft_error(theme, ComposerFailure::Notice { message }, &self.dispatch)
                    })
            });
        let pending_message = controller.sending();
        let pending_editor = self.pending_editor.state();
        let mut pending = pending_editor.borrow_mut();
        let (shown, thumbnails) = pending_message.clone().unwrap_or_default();
        if pending.text() != shown {
            pending.set_text(&shown);
        }
        let muted = theme.colors.text_muted;
        pending.set_styled_tokenizer(Some(Rc::new(move |text| {
            super::super::mentions::image_tokens(text, &thumbnails, muted)
        })));
        drop(pending);
        let queue = match &controller.target {
            ComposerTarget::Thread { thread, .. } => queue::queue(
                theme,
                host.queued(thread),
                if host.has_live_run(thread) {
                    queue::Pace::AfterTurn
                } else {
                    queue::Pace::Paused
                },
                controller.draft_editable(),
                &self.dispatch,
            ),
            ComposerTarget::NewThread { .. } => None,
        };
        let queue_button = (queue::by_touch(theme)
            && matches!(face, Primary::Send | Primary::InterruptSteer)
            && !disabled
            && controller.can_queue(host))
        .then(|| queue::button(theme, Rc::clone(&self.dispatch)));
        let edges = self.prompt_edges(theme);
        let prompt = match pending_message {
            Some(_) => self.pending_editor.prompt_with_scroll_key(
                "composer-pending-prompt",
                theme,
                PROMPT_NAME,
                placeholder,
                edges.scroll,
            ),
            None => self.editor.prompt_with_scroll_key(
                "composer-prompt",
                theme,
                PROMPT_NAME,
                placeholder,
                edges.scroll,
            ),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let attach = (!controller.questionnaire.writing_answer()).then(|| {
            let choose = Rc::clone(&self.dispatch);
            super::attach_button(theme, !controller.draft_editable(), move || {
                choose(ComposerAction::ChooseFiles);
            })
        });
        #[cfg(target_arch = "wasm32")]
        let attach = self
            .browser_files
            .as_ref()
            .filter(|_| !controller.questionnaire.writing_answer())
            .map(|files| super::attach_button(theme, !controller.draft_editable(), files.opener()));
        composer_card(
            theme,
            nested,
            CardParts {
                prompt,
                edges,
                prompt_alignment: AlignSelf::CENTER,
                attach,
                primary: primary(
                    theme,
                    face,
                    swap,
                    now,
                    disabled,
                    Rc::clone(&self.dispatch),
                    voice.into_iter().chain(queue_button).collect(),
                ),
                dictation,
                queue,
                questionnaires,
                attachments,
                mention_overlay,
                thread_error,
                draft_error,
            },
        )
        .on_input(
            aqua_ui::input::InputKind::DragOver,
            aqua_ui::input::EventPhase::Bubble,
            {
                let host = host_id;
                move |event| {
                    use aqua_ui::input::{InputResponse, RoutedInput};
                    let acceptable = matches!(
                        &event.input,
                        RoutedInput::DragOver { payload, .. }
                            if payload.get::<editor_core::DraggedThread>().is_some_and(|thread| {
                                thread.host == host
                                    && artisan_mentions::valid_thread_title(&thread.title)
                            })
                    );
                    InputResponse {
                        accept_drop: acceptable,
                        ..InputResponse::default()
                    }
                }
            },
        )
        .on_input(
            aqua_ui::input::InputKind::Drop,
            aqua_ui::input::EventPhase::Bubble,
            {
                let dispatch = Rc::clone(&self.dispatch);
                move |event| {
                    use aqua_ui::input::{InputResponse, RoutedInput};
                    match &event.input {
                        RoutedInput::Drop { payload, .. } => {
                            match payload.get::<editor_core::DraggedThread>() {
                                Some(thread) => {
                                    dispatch(ComposerAction::DroppedThread(thread.clone()));
                                    InputResponse::handled()
                                }
                                None => InputResponse::default(),
                            }
                        }
                        RoutedInput::ClipboardPaste(_)
                        | RoutedInput::ClipboardCut
                        | RoutedInput::TextVertical { .. }
                        | RoutedInput::TextMotion { .. }
                        | RoutedInput::Native(_)
                        | RoutedInput::PointerEnter(_)
                        | RoutedInput::PointerLeave(_)
                        | RoutedInput::TextPointer { .. }
                        | RoutedInput::TextContext { .. }
                        | RoutedInput::TextRangeActivated { .. }
                        | RoutedInput::FilesDropped { .. }
                        | RoutedInput::DragEnter { .. }
                        | RoutedInput::DragOver { .. }
                        | RoutedInput::DragLeave { .. }
                        | RoutedInput::DragEnd { .. } => InputResponse::default(),
                    }
                }
            },
        )
        .on_input(
            aqua_ui::input::InputKind::FilesDropped,
            aqua_ui::input::EventPhase::Bubble,
            move |event| {
                use aqua_ui::input::{InputResponse, RoutedInput};
                if let (
                    Some(instance),
                    RoutedInput::FilesDropped {
                        paths,
                        at: Some(at),
                    },
                ) = (instance, &event.input)
                    && !paths.is_empty()
                    && event.bounds.contains(*at)
                {
                    dispatch(ComposerAction::DroppedPaths {
                        paths: paths.to_vec(),
                        instance,
                        generation,
                    });
                    return InputResponse::handled();
                }
                InputResponse::default()
            },
        )
    }
}
