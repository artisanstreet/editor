use super::super::{Span, spans_text};
use super::{BodyServices, MarkdownPresenter, PresenterError};
use crate::ui::kit::{Space, Spaced};
use crate::ui::media::source::MediaSource;
use crate::ui::rich::media::{audio::AudioBlock, image::ImageBlock};
use crate::ui::theme::ArtisanTheme;
use aqua_ui::{
    element::{Container, Element},
    style::Length,
};
use artisan_api::media::{MediaKind, MediaLink};
use std::rc::Rc;
use std::sync::Arc;

struct Link<'a> {
    target: MediaLink<'a>,
    label: &'a [Span],
}

impl Link<'_> {
    fn labeled(&self) -> (MediaSource, String) {
        (self.target.source.to_owned().into(), spans_text(self.label))
    }
}

fn has_prose(spans: &[Span]) -> bool {
    spans.iter().any(|span| match span {
        Span::Image { .. } => false,
        Span::Text(text) => !text.trim().is_empty(),
        Span::Emphasis(inner) | Span::Strong(inner) => has_prose(inner),
        Span::Link { .. }
        | Span::Html(_)
        | Span::Code(_)
        | Span::Command(_)
        | Span::MentionLead { .. }
        | Span::MentionTail { .. } => true,
    })
}

fn collect<'a>(spans: &'a [Span], links: &mut Vec<Link<'a>>) {
    for span in spans {
        match span {
            Span::Image { label, destination } => {
                if let Some(target) = MediaLink::image(destination) {
                    links.push(Link { target, label });
                }
            }
            Span::Link { label, destination } => {
                if let Some(target) = MediaLink::parse(destination) {
                    links.push(Link { target, label });
                } else {
                    collect(label, links);
                }
            }
            Span::Emphasis(inner) | Span::Strong(inner) => collect(inner, links),
            Span::Text(_)
            | Span::Code(_)
            | Span::Html(_)
            | Span::Command(_)
            | Span::MentionLead { .. }
            | Span::MentionTail { .. } => {}
        }
    }
}

impl MarkdownPresenter {
    pub(super) fn release_links(&self, id: &str, row: usize) {
        let prefix = format!("{id}-link-{row}-");
        if let Some(keys) = self.image_ids.borrow_mut().get_mut(id) {
            keys.retain(|key| {
                if key.starts_with(&prefix) {
                    self.images.borrow_mut().remove(key);
                    false
                } else {
                    true
                }
            });
        }
        if let Some(keys) = self.audio_ids.borrow_mut().get_mut(id) {
            keys.retain(|key| {
                if key.starts_with(&prefix) {
                    self.audio.release(key);
                    false
                } else {
                    true
                }
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.videos.release(&prefix);
    }

    pub(super) fn linked_media(
        &self,
        id: &str,
        row: usize,
        spans: Option<&[Span]>,
        prose: Element,
        theme: &ArtisanTheme,
        services: BodyServices<'_>,
    ) -> Result<Element, PresenterError> {
        let Some(spans) = spans else {
            return Ok(prose);
        };
        let mut links = Vec::new();
        collect(spans, &mut links);
        if links.is_empty() {
            return Ok(prose);
        }
        let Some(media) = self.media_services.borrow().get(id).cloned() else {
            return Ok(prose);
        };
        self.media_invalidations
            .borrow_mut()
            .insert(id.to_owned(), Rc::clone(services.invalidate));
        let mut column = Container::column()
            .width(Length::Pct(100.0))
            .spaced(Space::S8);
        if has_prose(spans) {
            column = column.child(prose);
        }
        let mut index = 0;
        for group in links.chunk_by(|a, b| a.target.kind == b.target.kind) {
            for chunk in group.chunks(16) {
                let key = format!("{id}-link-{row}-{index}");
                match chunk[0].target.kind {
                    MediaKind::Image => {
                        let model = Arc::new(ImageBlock::linked(chunk.iter().map(Link::labeled)));
                        column = column.child(self.image_view(
                            id,
                            &key,
                            &model,
                            theme,
                            &media,
                            services.invalidate,
                        )?);
                    }
                    MediaKind::Audio => {
                        let block = AudioBlock::linked(chunk.iter().map(Link::labeled));
                        self.audio_ids
                            .borrow_mut()
                            .entry(id.to_owned())
                            .or_default()
                            .insert(key.clone());
                        column = column.child(block.view(
                            &key,
                            theme,
                            Some(&media.fetcher),
                            &media.audio_assets,
                            &media.player,
                            &self.audio,
                            services.glyph,
                            services.invalidate,
                        ));
                    }
                    MediaKind::Video =>
                    {
                        #[cfg(not(target_arch = "wasm32"))]
                        for (offset, link) in chunk.iter().enumerate() {
                            let (source, name) = link.labeled();
                            column = column.child(self.videos.view(
                                format!("{key}-{offset}"),
                                source,
                                &name,
                                theme,
                                &media,
                                services.invalidate,
                            ));
                        }
                    }
                }
                index += chunk.len();
            }
        }
        Ok(column.build())
    }
}

#[cfg(test)]
#[path = "../../../../tests/markdown/presenter/links.rs"]
mod tests;
