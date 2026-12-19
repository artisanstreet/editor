mod page;

#[derive(Debug)]
pub(crate) struct Browser {
    pub name: String,
}

impl Browser {
    #[expect(
        clippy::unused_self,
        reason = "the desktop Editor's browser needs itself to search"
    )]
    pub(crate) fn search(&self, text: &str) -> Result<(), crate::shell::OpenUrlError> {
        crate::shell::open_url(&page::search_page(text))
    }
}

pub(crate) type Found = (Option<Browser>, Option<aqua::prelude::FileIcon>);

#[expect(
    clippy::unnecessary_wraps,
    reason = "the desktop Editor's lookup can fail to start"
)]
pub(crate) fn look_up(
    _preferred: Option<String>,
) -> std::io::Result<std::sync::mpsc::Receiver<Found>> {
    let (found, receiver) = std::sync::mpsc::channel();
    let google = Browser {
        name: "Google".to_owned(),
    };
    found
        .send((Some(google), None))
        .expect("invariant: the lookup's receiver is still held here");
    Ok(receiver)
}
