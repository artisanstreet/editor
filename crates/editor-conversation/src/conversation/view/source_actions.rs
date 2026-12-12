use aqua_ui::element::{Container, Element};
use aqua_ui::style::Length;
use editor_ui::kit::{Button, ButtonTone, TextRole};
use editor_ui::theme::ArtisanTheme;
use std::rc::Rc;
use std::sync::Arc;

const CLIPBOARD_MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub enum CopySource {
    Text(Arc<str>),
    Live(Arc<ropey::Rope>),
}

impl CopySource {
    pub(crate) fn from_parts(live: Option<Arc<ropey::Rope>>, text: Arc<str>) -> Self {
        live.map_or_else(|| Self::Text(text), Self::Live)
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Live(text) => text.len_bytes(),
        }
    }
    pub fn into_text(self) -> String {
        match self {
            Self::Text(text) => text.to_string(),
            Self::Live(text) => text.to_string(),
        }
    }
}

fn copy_action(
    key: String,
    theme: &ArtisanTheme,
    source: CopySource,
    copy: Rc<dyn Fn(CopySource)>,
) -> Element {
    let admitted = source.bytes() <= CLIPBOARD_MAX_BYTES;
    let label = match &source {
        CopySource::Text(_) => "Copy full content",
        CopySource::Live(_) => "Copy live preview",
    };
    let button = Button::text(key, *theme, ButtonTone::Quiet, label)
        .disabled(!admitted)
        .on_activate(move |_| {
            if admitted {
                copy(source.clone());
            }
        })
        .build();
    let mut root = Container::column().width(Length::Pct(100.0)).child(button);
    if !admitted {
        root = root.child(
            TextRole::Label
                .text(theme, "Full content exceeds the 32 MiB clipboard limit.")
                .build(),
        );
    }
    root.build()
}

pub(crate) fn failed_body(
    theme: &ArtisanTheme,
    error: String,
    key: String,
    source: CopySource,
    copy: Rc<dyn Fn(CopySource)>,
) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .child(TextRole::Label.text(theme, error).build())
        .child(copy_action(key, theme, source, copy))
        .build()
}
