use super::{BlobAction, RowFactory};
use artisan_api::ItemKind;
use editor_ui::kit::{Button, ButtonTone, Space, Spaced, TextRole};
use std::rc::Rc;

#[derive(Clone, Copy, Debug)]
pub(super) enum Placement {
    Transcript {
        width: f32,
    },
    Attached {
        index: usize,
        position: usize,
        edge: f32,
    },
    Message {
        width: f32,
    },
}

impl Placement {
    const fn sent(self) -> Option<usize> {
        match self {
            Self::Transcript { .. } => None,
            Self::Attached { index, .. } => Some(index),
            Self::Message { .. } => Some(0),
        }
    }
}

pub(super) fn sent_images(item: &artisan_api::Item) -> &[artisan_api::BlobHash] {
    match &item.kind {
        ItemKind::UserMessage { images, .. } => images,
        ItemKind::AssistantMessage { .. }
        | ItemKind::Tool { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Question { .. }
        | ItemKind::Plan { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => &[],
    }
}

fn attachment_order(text: &artisan_api::TextContent, count: usize) -> impl Iterator<Item = usize> {
    let marks = text
        .inline()
        .filter(|_| count > 1)
        .into_iter()
        .flat_map(move |body| artisan_mentions::image_marks(body, count));
    let mut seen = vec![false; count];
    marks
        .map(|mark| {
            let artisan_mentions::MentionKind::Image(index) = mark.kind else {
                unreachable!("invariant: image marks only name images");
            };
            index
        })
        .chain(0..count)
        .filter(move |&index| {
            let shown = seen
                .get_mut(index)
                .expect("invariant: image marks refer to attached images");
            !std::mem::replace(shown, true)
        })
}

impl RowFactory {
    pub(super) fn inline_images(
        &self,
        item: &artisan_api::Item,
    ) -> Vec<Option<aqua_core::ImageRef>> {
        use editor_core::host::BlobImage;
        use editor_ui::media_frame::MediaFrame;
        let ItemKind::UserMessage { text, .. } = &item.kind else {
            return Vec::new();
        };
        let images = sent_images(item);
        let width = MediaFrame::sent_attachment_edge(text.byte_len() != 0, images.len());
        let edge = artisan_api::Edge::covering(width * 2.0, self.blob_images.scale);
        images
            .iter()
            .map(
                |hash| match self.blob_images.images.observe(hash, edge).current() {
                    Some(BlobImage::Ready(image)) => Some((*image).clone().into()),
                    Some(BlobImage::Loading | BlobImage::Failed(_)) | None => None,
                },
            )
            .collect()
    }

    pub(super) fn user_attachments(
        &self,
        cx: &super::realize::RowContext<'_>,
        item: &artisan_api::Item,
    ) -> Option<aqua_ui::element::Element> {
        use aqua_ui::element::Container;
        use aqua_ui::style::{Length, Style};
        use editor_ui::media_frame::MediaFrame;
        let ItemKind::UserMessage { text, images, .. } = &item.kind else {
            return None;
        };
        if images.is_empty() {
            return None;
        }
        let owner = cx.owner;
        let maximum = editor_ui::chat_bubble::ChatBubbleSegment::MAX_WIDTH;
        let available = cx.content_width.map_or(maximum, |viewport| {
            super::super::reading_width(viewport, self.theme.form).clamp(1.0, maximum)
        });
        if let ([hash], true) = (images.as_slice(), text.byte_len() == 0) {
            return Some(self.blob_frame(
                owner,
                item,
                hash,
                Placement::Message { width: available },
            ));
        }
        let width = MediaFrame::sent_attachment_edge(text.byte_len() != 0, images.len());
        let mut row = Container::row().spaced(Space::S2).style(
            Style::new()
                .wrap(true)
                .min_width(Length::Px(0.0))
                .max_width(Length::Px(available))
                .justify(aqua_ui::JustifyContent::END),
        );
        for (position, index) in attachment_order(text, images.len()).enumerate() {
            let hash = images
                .get(index)
                .expect("invariant: attachment order contains only message images");
            row = row.child(self.blob_frame(
                owner,
                item,
                hash,
                Placement::Attached {
                    index,
                    position,
                    edge: width.min(available),
                },
            ));
        }
        Some(row.build())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one frame per blob state, from loading through failed retry to the opened image"
    )]
    pub(super) fn blob_frame(
        &self,
        owner: &super::super::row_cache::RowOwner,
        item: &artisan_api::Item,
        hash: &artisan_api::BlobHash,
        placement: Placement,
    ) -> aqua_ui::element::Element {
        use aqua_ui::element::Container;
        use aqua_ui::style::{Length, Style};
        use editor_core::host::{BlobImage, ImageSurface};
        use editor_ui::media_frame::MediaFrame;
        let attachment = placement.sent();
        let resources = &self.blob_images;
        let edge = match placement {
            Placement::Attached { edge, .. } => {
                artisan_api::Edge::covering(edge * 2.0, resources.scale)
            }
            Placement::Transcript { .. } | Placement::Message { .. } => {
                artisan_api::Edge::covering(
                    editor_ui::chat_bubble::ChatBubbleSegment::MAX_WIDTH,
                    resources.scale,
                )
            }
        };
        let view = resources.images.observe(hash, edge);
        let state = view.current();
        let preparation = match &state {
            Some(BlobImage::Failed(_)) => super::Preparation::Paint,
            Some(BlobImage::Ready(image))
                if !matches!(image.status(), aqua::images::ImageStatus::Pending) =>
            {
                super::Preparation::Ready
            }
            None | Some(BlobImage::Loading | BlobImage::Ready(_)) => match placement {
                Placement::Attached { .. } => super::Preparation::Paint,
                Placement::Message { .. } | Placement::Transcript { .. } => {
                    super::Preparation::Layout
                }
            },
        };
        self.preparation
            .set(self.preparation.get().max(preparation));
        let image = match &state {
            Some(BlobImage::Ready(image)) => Some((**image).clone()),
            _ => None,
        };
        let now = self.now;
        let arrival = owner.motion.borrow_mut().arrival(
            format!("image-{hash}-{attachment:?}"),
            image.is_some(),
            self.instant_reveal(),
            now,
        );
        let content = match (&state, &image) {
            (_, Some(image)) if matches!(placement, Placement::Attached { .. }) => {
                MediaFrame::thumbnail(image.clone())
            }
            (_, Some(image)) => MediaFrame::image_content(image.clone()),
            (Some(BlobImage::Failed(_)), _) => {
                let emit = Rc::clone(&resources.emit);
                let active = Rc::clone(&self.active);
                let id = item.id.clone();
                let seq = item.seq;
                let retry_hash = hash.clone();
                let retry_id = attachment.map_or_else(
                    || format!("retry-image-{hash}"),
                    |index| format!("retry-sent-{}-{index}", item.id),
                );
                let load = move |_| {
                    if active.get() {
                        emit(
                            id.clone(),
                            seq,
                            BlobAction::Load {
                                hash: retry_hash.clone(),
                                edge,
                                retry: true,
                            },
                        );
                    }
                };
                let retry = match placement {
                    Placement::Attached { edge, .. } => {
                        MediaFrame::sent_attachment_retry(&self.theme, retry_id, edge, load)
                    }
                    Placement::Message { .. } | Placement::Transcript { .. } => {
                        Button::text(retry_id, self.theme, ButtonTone::Neutral, "Try again")
                            .on_activate(load)
                            .build()
                    }
                };
                let column = Container::column()
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0))
                    .style(
                        Style::new()
                            .align(aqua_ui::AlignItems::CENTER)
                            .justify(aqua_ui::JustifyContent::CENTER),
                    );
                match placement {
                    Placement::Attached { .. } => column.child(retry).build(),
                    Placement::Message { .. } => column
                        .padded(Space::S8)
                        .child(
                            TextRole::Caption
                                .text(&self.theme, "Couldn't load".to_owned())
                                .hsl_color(self.theme.colors.text_muted.to_reference_text_color())
                                .build(),
                        )
                        .child(retry)
                        .build(),
                    Placement::Transcript { .. } => {
                        MediaFrame::unavailable(&self.theme, Some(retry))
                    }
                }
            }
            _ if attachment.is_none() => MediaFrame::placeholder(&self.theme),
            _ => MediaFrame::sent_attachment_placeholder(&self.theme),
        };
        let content = match arrival {
            Some(progress) => super::super::motion::arrived(content, progress),
            None => content,
        };
        let aspect = image
            .as_ref()
            .and_then(|image| match image.status() {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "image dimensions are bounded by the decoder"
                )]
                aqua::images::ImageStatus::Ready { width, height } => {
                    Some(width as f32 / height.max(1) as f32)
                }
                aqua::images::ImageStatus::Pending
                | aqua::images::ImageStatus::Failed(_)
                | aqua::images::ImageStatus::Cancelled => None,
            })
            .unwrap_or(16.0 / 9.0);
        let surface = match state {
            Some(BlobImage::Failed(_)) => ImageSurface::Opaque,
            _ => ImageSurface::for_preview(image.as_ref()),
        };
        let mut frame = match placement {
            Placement::Transcript { width } => {
                MediaFrame::transcript_image(self.theme, aspect, width, content).surface(surface)
            }
            Placement::Attached { edge, .. } => MediaFrame::sent_attachment(self.theme, content)
                .sent_attachment_width(edge)
                .error(matches!(state, Some(BlobImage::Failed(_)))),
            Placement::Message { width } => MediaFrame::message_image(
                self.theme,
                image.as_ref().map_or(1.0, |_| aspect),
                width,
                content,
            )
            .surface(surface),
        };
        let emit = Rc::clone(&resources.emit);
        let active = Rc::clone(&self.active);
        let id = item.id.clone();
        let seq = item.seq;
        let visible_hash = hash.clone();
        frame = frame.on_visible(move || {
            if active.get() && view.current().is_none() {
                emit(
                    id.clone(),
                    seq,
                    BlobAction::Load {
                        hash: visible_hash.clone(),
                        edge,
                        retry: false,
                    },
                );
            }
        });
        if let Some(index) = attachment {
            frame = frame.debug_selector(format!("sent-image-{}-{index}", item.id));
        }
        if let Some(image) = image {
            let opener_key = attachment.map_or_else(
                || format!("image-{hash}"),
                |index| format!("sent-image-{}-{index}", item.id),
            );
            let emit = Rc::clone(&resources.emit);
            let active = Rc::clone(&self.active);
            let id = item.id.clone();
            let open_hash = hash.clone();
            let key = opener_key.clone();
            frame = frame.on_activate(
                opener_key,
                if attachment.is_some() {
                    "View attached image"
                } else {
                    "View image"
                },
                move |_| {
                    if active.get() {
                        emit(
                            id.clone(),
                            seq,
                            BlobAction::Open {
                                hash: open_hash.clone(),
                                image: image.clone(),
                                opener_key: key.clone(),
                            },
                        );
                    }
                },
            );
        }
        let frame = frame.build();
        match placement {
            Placement::Attached {
                index,
                position,
                edge,
            } => {
                let ItemKind::UserMessage { images, .. } = &item.kind else {
                    unreachable!(
                        "invariant: sent attachment {index} of item {} belongs to a user message",
                        item.id
                    )
                };
                let count = images.len();
                frame.style(
                    Style::new().transform(MediaFrame::sent_attachment_tilt(position, count, edge)),
                )
            }
            Placement::Message { .. } => frame,
            Placement::Transcript { .. } => Container::new()
                .width(Length::Pct(100.0))
                .style(Style::new().max_width(Length::Px(
                    editor_ui::chat_bubble::ChatBubbleSegment::MAX_WIDTH,
                )))
                .child(frame)
                .build(),
        }
    }
}
