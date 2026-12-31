use artisan_api::{ItemKind, Phase, Status, TextContent};
use editor_ui::markdown::bare_url_ranges;
use editor_ui::text::slice::slice;
use url::Url;

#[derive(Debug, Default)]
pub struct Links {
    pub pull: Option<Url>,
    pub preview: Option<Url>,
}

impl Links {
    pub(crate) fn latest(conversation: &crate::conversation::controller::Conversation) -> Self {
        let Some(view) = conversation
            .view
            .as_ref()
            .filter(|_| conversation.agent.is_none())
        else {
            return Self::default();
        };
        for item in view.items.values().rev() {
            if matches!(item.kind, ItemKind::UserMessage { .. }) {
                break;
            }
            if let ItemKind::AssistantMessage {
                phase: Phase::Final,
                text,
            } = &item.kind
            {
                if let TextContent::Inline(body) = text
                    && item.status == Status::Done
                {
                    return Self::from_reply(body);
                }
                break;
            }
        }
        Self::default()
    }

    #[must_use]
    pub fn from_reply(body: &str) -> Self {
        let mut links = Self::default();
        for range in bare_url_ranges(body) {
            let Ok(url) = Url::parse(slice(body, range)) else {
                continue;
            };
            if !url.username().is_empty() || url.password().is_some() {
                continue;
            }
            match url.host_str() {
                Some("github.com")
                    if url.scheme() == "https" && url.port().is_none() && links.pull.is_none() =>
                {
                    let path = url.path().trim_matches('/').split('/').collect::<Vec<_>>();
                    if let [owner, repo, "pull", number] = path.as_slice()
                        && !owner.is_empty()
                        && !repo.is_empty()
                        && number.parse::<std::num::NonZeroU64>().is_ok()
                    {
                        links.pull = Some(url);
                    }
                }
                Some("localhost" | "127.0.0.1" | "[::1]")
                    if url.port().is_some() && links.preview.is_none() =>
                {
                    links.preview = Some(url);
                }
                _ => {}
            }
            if links.pull.is_some() && links.preview.is_some() {
                break;
            }
        }
        links
    }
}
