use super::super::visual::BodyContext;
use super::{CodeServices, MarkdownPresenter, PresenterError};
use crate::ui::kit::{Space, Spaced};
use crate::ui::theme::ArtisanTheme;
use aqua_text::document::SelectionSource;
use aqua_ui::element::{Element, ui};
use aqua_ui::style::Length;
use std::rc::Rc;

pub(super) fn code_card(
    fence: &super::super::fence::Fence,
    id: &str,
    body: BodyContext<'_>,
    document: aqua_text::document::SelectionDocumentId,
    sources: &[SelectionSource],
    code: Option<&CodeServices>,
    note: Option<&editor_core::Problem>,
) -> Result<Element, PresenterError> {
    let theme = body.theme;
    let services = code.ok_or(PresenterError::Unavailable("code copy services"))?;
    let card = fence.render(
        id,
        theme,
        document,
        sources,
        services.copy_enabled.then(|| Rc::clone(&services.copy)),
        body.on_color.cloned(),
    );
    Ok(if let Some(note) = note {
        ui::Container::column()
            .width(Length::Pct(100.0))
            .spaced(Space::S6)
            .child(card)
            .child(
                crate::ui::kit::ProblemNotice::new(format!("{id}-problem"), *theme, note).build(),
            )
            .build()
    } else {
        card
    })
}

impl MarkdownPresenter {
    pub fn code_services(
        &self,
        owner: &str,
        theme: &ArtisanTheme,
        reduced_motion: bool,
        effect: Rc<dyn Fn(crate::ui::code_copy::CopyEffect)>,
        copy_enabled: bool,
    ) -> CodeServices {
        let theme = *theme;
        let states = Rc::clone(&self.copies);
        let owner = owner.to_owned();
        CodeServices {
            copy: Rc::new(move |id, source| {
                let controller = states
                    .borrow_mut()
                    .entry(owner.clone())
                    .or_default()
                    .entry(id.to_owned())
                    .or_default()
                    .clone();
                let now = web_time::Instant::now();
                if controller.frame(now, reduced_motion).animating {
                    effect(crate::ui::code_copy::CopyEffect::RequestFrame);
                }
                let emit = Rc::clone(&effect);
                crate::ui::code_copy::CodeCopyButton::new(
                    id.to_owned(),
                    source.to_owned(),
                    theme,
                    controller,
                    reduced_motion,
                    move |event| emit(event),
                )
                .build(now)
            }),
            copy_enabled,
        }
    }
}
