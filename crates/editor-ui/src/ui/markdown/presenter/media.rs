use super::{MarkdownPresenter, MediaServices, PresenterError, RichCall, enveloped};
use crate::ui::rich::{self};
use aqua_ui::element::Element;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

impl MarkdownPresenter {
    pub(super) fn render_model(
        &self,
        model: &rich::media::model::ModelBlock,
        call: RichCall<'_>,
    ) -> Result<Element, PresenterError> {
        let RichCall {
            entry,
            envelope,
            id,
            theme,
            invalidate,
            ..
        } = call;
        let media = self
            .media_services
            .borrow()
            .get(id)
            .cloned()
            .ok_or(PresenterError::Unavailable("measured media services"))?;
        if !media.scale.is_finite() || media.scale <= 0.0 {
            return Err(PresenterError::Unavailable("model device scale"));
        }
        let block_id = format!("{id}-rich-{}-model", entry.id);
        self.model_ids
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .insert(block_id.clone());
        let hovered = Rc::clone(
            self.model_hover
                .borrow_mut()
                .entry(block_id.clone())
                .or_insert_with(|| Rc::new(Cell::new(false))),
        );
        let services = rich::media::model::services(
            &block_id,
            theme,
            media.model_assets.clone(),
            Rc::clone(&media.model_capability),
            Rc::clone(&media.effect),
            hovered,
            Rc::clone(invalidate),
        );
        let content = model.view(
            &block_id,
            media.width,
            media.scale,
            Some(&media.fetcher),
            &self.models.clone(),
            &services,
        );
        Ok(enveloped(theme, envelope, content))
    }

    pub(super) fn render_image(
        &self,
        model: &Arc<rich::media::image::ImageBlock>,
        call: RichCall<'_>,
    ) -> Result<Element, PresenterError> {
        let RichCall {
            entry,
            envelope,
            id,
            theme,
            invalidate,
            ..
        } = call;
        let services = self
            .media_services
            .borrow()
            .get(id)
            .cloned()
            .ok_or(PresenterError::Unavailable("measured media services"))?;
        let block_id = format!("{id}-rich-{}-image", entry.id);
        let content = self.image_view(id, &block_id, model, theme, &services, invalidate)?;
        Ok(enveloped(theme, envelope, content))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one image block render covering fetch, open, retry and caption"
    )]
    pub(super) fn image_view(
        &self,
        id: &str,
        block_id: &str,
        model: &Arc<rich::media::image::ImageBlock>,
        theme: &crate::ui::theme::ArtisanTheme,
        services: &MediaServices,
        invalidate: &Rc<dyn Fn()>,
    ) -> Result<Element, PresenterError> {
        self.image_ids
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .insert(block_id.to_owned());
        let scope_key = format!(
            "{}:{}",
            services.fetcher.scope(),
            services.fetcher.asset_owner("image", false)
        );
        let shown = services.shown_size();
        let state = {
            let mut states = self.images.borrow_mut();
            let state = states.entry(block_id.to_owned()).or_insert_with(|| {
                let state = rich::media::image::ImageState::new(
                    model,
                    services.fetcher.clone(),
                    services.images.clone(),
                    shown,
                );
                state.wake_mailbox().set_waker(Arc::clone(&services.wake));
                (
                    Arc::clone(model),
                    scope_key.clone(),
                    Rc::new(RefCell::new(state)),
                )
            });
            if state.1 != scope_key
                || (!Arc::ptr_eq(&state.0, model) && !state.0.same_pictures(model))
            {
                let replacement = rich::media::image::ImageState::new(
                    model,
                    services.fetcher.clone(),
                    services.images.clone(),
                    shown,
                );
                replacement
                    .wake_mailbox()
                    .set_waker(Arc::clone(&services.wake));
                *state = (
                    Arc::clone(model),
                    scope_key,
                    Rc::new(RefCell::new(replacement)),
                );
            }
            state
                .2
                .borrow()
                .wake_mailbox()
                .set_waker(Arc::clone(&services.wake));
            Rc::clone(&state.2)
        };
        let mut image_state = state.borrow_mut();
        if !image_state.resize(shown) {
            image_state.refresh();
        }
        drop(image_state);
        let event_state = Rc::downgrade(&state);
        let event_id = block_id.to_owned();
        let effect = Rc::clone(&services.effect);
        let refresh = Rc::clone(invalidate);
        let emit: Rc<dyn Fn(rich::media::image::Action)> = Rc::new(move |action| {
            let Some(state) = event_state.upgrade() else {
                return;
            };
            match action {
                rich::media::image::Action::Open { index, image } => {
                    let (fetcher, sources) = state.borrow().preview_sources();
                    effect(crate::ui::media::preview::Effect::Open(
                        crate::ui::media::preview::OpenPreview {
                            fetcher,
                            subject: crate::ui::media::preview::Subject::Gallery {
                                sources,
                                index,
                                image,
                            },
                            opener_key: format!("{event_id}-image-{index}"),
                        },
                    ));
                }
                rich::media::image::Action::Retry(index) => {
                    if state.borrow_mut().retry(index) {
                        refresh();
                    }
                }
                rich::media::image::Action::AllowRemote => {
                    state.borrow_mut().allow_remote();
                    refresh();
                }
                rich::media::image::Action::CopyPath { index, position } => {
                    let (_, sources) = state.borrow().preview_sources();
                    if let Some(source) = sources.get(index) {
                        effect(crate::ui::media::preview::Effect::ShowCopyMenu(
                            rich::actions::ShowCopyMenu {
                                position,
                                entries: vec![rich::actions::CopyEntry::primary(
                                    "Copy Image Path",
                                    source.raw().to_owned(),
                                )],
                            },
                        ));
                    }
                }
            }
        });
        let content = state
            .borrow()
            .view(model, theme, block_id, services.width, &emit)
            .map_err(PresenterError::Unavailable)?;
        Ok(content)
    }

    pub(super) fn render_audio(
        &self,
        block: &rich::media::audio::AudioBlock,
        call: RichCall<'_>,
    ) -> Result<Element, PresenterError> {
        let RichCall {
            entry,
            envelope,
            id,
            theme,
            glyph,
            invalidate,
            ..
        } = call;
        let services = self
            .media_services
            .borrow()
            .get(id)
            .cloned()
            .ok_or(PresenterError::Unavailable("media services"))?;
        let block_id = format!("{id}-rich-{}-audio", entry.id);
        self.audio_ids
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .insert(block_id.clone());
        let content = block.view(
            &block_id,
            theme,
            Some(&services.fetcher),
            &services.audio_assets,
            &services.player,
            &self.audio,
            glyph,
            invalidate,
        );
        Ok(enveloped(theme, envelope, content))
    }

    pub(super) fn render_image_compare(
        &self,
        model: &rich::media::image_compare::ImageCompare,
        call: RichCall<'_>,
    ) -> Result<Element, PresenterError> {
        let RichCall {
            entry,
            envelope,
            id,
            theme,
            invalidate,
            ..
        } = call;
        let services = self
            .media_services
            .borrow()
            .get(id)
            .cloned()
            .ok_or(PresenterError::Unavailable("measured media services"))?;
        let block_id = format!("{id}-rich-{}-image-compare", entry.id);
        self.image_comparison_ids
            .borrow_mut()
            .entry(id.to_owned())
            .or_default()
            .insert(block_id.clone());
        let scope_key = format!(
            "{}:{}",
            services.fetcher.scope(),
            services.fetcher.asset_owner("before", false)
        );
        let shown = services.shown_size();
        let state = {
            let mut states = self.image_comparisons.borrow_mut();
            let entry = states.entry(block_id.clone()).or_insert_with(|| {
                let state = rich::media::image_compare::view::CompareState::new(
                    model,
                    services.fetcher.clone(),
                    services.images.clone(),
                    shown,
                );
                state.wake_mailbox().set_waker(Arc::clone(&services.wake));
                (scope_key.clone(), Rc::new(RefCell::new(state)))
            });
            let changed = entry.0 != scope_key;
            entry
                .1
                .borrow_mut()
                .reconcile(model, services.fetcher.clone(), changed);
            entry.0 = scope_key;
            entry
                .1
                .borrow()
                .wake_mailbox()
                .set_waker(Arc::clone(&services.wake));
            Rc::clone(&entry.1)
        };
        let mut compare_state = state.borrow_mut();
        if !compare_state.resize(shown) {
            compare_state.refresh();
        }
        drop(compare_state);
        let state_for_events = Rc::downgrade(&state);
        let refresh = Rc::clone(invalidate);
        let effect = Rc::clone(&services.effect);
        let fetcher = services.fetcher.clone();
        let opener_key = format!("{block_id}-frame");
        let comparison = Rc::new(model.clone());
        let emit = Rc::new(move |action| {
            use crate::ui::media::preview::{Effect, OpenPreview, Subject};
            if let Some(state) = state_for_events.upgrade() {
                let open = state.borrow().opens(action);
                let changed = state.borrow_mut().dispatch(action);
                if open {
                    effect(Effect::Open(OpenPreview {
                        fetcher: fetcher.clone(),
                        subject: Subject::Comparison {
                            model: Rc::clone(&comparison),
                            state,
                            invalidate: Rc::clone(&refresh),
                        },
                        opener_key: opener_key.clone(),
                    }));
                } else if changed {
                    refresh();
                }
            }
        });
        let content = state
            .borrow()
            .view(model, theme, &block_id, services.width, emit)
            .map_err(PresenterError::Unavailable)?;
        Ok(enveloped(theme, envelope, content))
    }

    pub fn bind_media(&self, ctx: &aqua::AppCtx<'_>, window: aqua::prelude::AquaWindowId) {
        self.audio.bind(ctx, window);
        self.models.bind(ctx, window);
    }

    pub fn drain_media(&self) -> bool {
        let mut changed = self.audio.drain();
        #[cfg(not(target_arch = "wasm32"))]
        {
            changed |= self.videos.drain();
        }
        let assets = self
            .media_services
            .borrow()
            .values()
            .next()
            .map(|services| services.image_assets.clone());
        if let Some(assets) = assets {
            changed |= self.models.drain(&assets);
        }
        for (_, _, state) in self.images.borrow().values() {
            changed |= state.borrow_mut().refresh();
        }
        for (_, state) in self.image_comparisons.borrow().values() {
            changed |= state.borrow_mut().refresh();
        }
        if changed {
            let invalidations: Vec<_> = self
                .media_invalidations
                .borrow()
                .values()
                .cloned()
                .collect();
            for invalidate in invalidations {
                invalidate();
            }
        }
        changed
    }

    pub fn set_media_services(
        &self,
        owner: &str,
        services: MediaServices,
    ) -> Result<(), PresenterError> {
        if !services.width.is_finite() || services.width <= 0.0 {
            return Err(PresenterError::Unavailable("measured media width"));
        }
        self.media_services
            .borrow_mut()
            .insert(owner.to_owned(), services);
        Ok(())
    }
}
