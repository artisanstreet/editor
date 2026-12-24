use crate::shared::{clipboard::ClipboardItem, platform::Clipboard};
use artisan_api::desktop::shared::{ClipboardFailure, ClipboardText, IMAGE_LIMIT};
use desktop_service::ipc::{ScreenSession, SessionScene};
use objc2::available;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardAccessBehavior,
    NSPasteboardType, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
};
use objc2_foundation::{NSData, NSDictionary, NSString};
use tokio::sync::watch;

#[derive(Debug)]
pub struct MacClipboard {
    session: watch::Receiver<ScreenSession>,
}

fn png_of(picture: &NSData) -> Result<Vec<u8>, ClipboardFailure> {
    NSBitmapImageRep::imageRepWithData(picture)
        .and_then(|picture| {
            picture
                .downcast_ref::<NSBitmapImageRep>()
                .and_then(|picture| unsafe {
                    picture.representationUsingType_properties(
                        NSBitmapImageFileType::PNG,
                        &NSDictionary::new(),
                    )
                })
        })
        .map(|png| png.to_vec())
        .ok_or(ClipboardFailure::Failed)
}

fn forbidden(board: &NSPasteboard) -> bool {
    available!(macos = 15.4) && board.accessBehavior() == NSPasteboardAccessBehavior::AlwaysDeny
}

fn read() -> Result<ClipboardItem, ClipboardFailure> {
    let board = NSPasteboard::generalPasteboard();
    if forbidden(&board) {
        return Err(ClipboardFailure::Denied);
    }
    let holds = |kind: &NSPasteboardType| {
        board
            .types()
            .is_some_and(|kinds| kinds.containsObject(kind))
    };
    let (string, png, tiff) = unsafe {
        (
            NSPasteboardTypeString,
            NSPasteboardTypePNG,
            NSPasteboardTypeTIFF,
        )
    };
    if holds(string) {
        let text = board
            .stringForType(string)
            .ok_or(ClipboardFailure::Denied)?;
        return ClipboardText::try_from(text.to_string())
            .map(ClipboardItem::Text)
            .map_err(|error| {
                tracing::info!(%error, "read the clipboard");
                ClipboardFailure::TooLarge
            });
    }
    let picture = if holds(png) {
        board
            .dataForType(png)
            .ok_or(ClipboardFailure::Denied)?
            .to_vec()
    } else if holds(tiff) {
        let picture = board.dataForType(tiff).ok_or(ClipboardFailure::Denied)?;
        png_of(&picture)?
    } else {
        return Err(ClipboardFailure::Empty);
    };
    if picture.len() > IMAGE_LIMIT {
        Err(ClipboardFailure::TooLarge)
    } else {
        Ok(ClipboardItem::Png(picture))
    }
}

fn write(item: &ClipboardItem) -> Result<(), ClipboardFailure> {
    let board = NSPasteboard::generalPasteboard();
    let written = match item {
        ClipboardItem::Text(text) => {
            board.clearContents();
            board.setString_forType(&NSString::from_str(text.as_str()), unsafe {
                NSPasteboardTypeString
            })
        }
        ClipboardItem::Png(png) => {
            let picture = NSData::with_bytes(png);
            if NSBitmapImageRep::imageRepWithData(&picture).is_none() {
                return Err(ClipboardFailure::Failed);
            }
            board.clearContents();
            board.setData_forType(Some(&picture), unsafe { NSPasteboardTypePNG })
        }
    };
    if written {
        Ok(())
    } else {
        Err(ClipboardFailure::Failed)
    }
}

impl MacClipboard {
    pub(super) const fn open(session: watch::Receiver<ScreenSession>) -> Self {
        Self { session }
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, ClipboardFailure> + Send + 'static,
    ) -> Result<T, ClipboardFailure> {
        match self.session.borrow().scene {
            SessionScene::Active { .. } => {}
            SessionScene::Locked { .. } | SessionScene::SignIn => {
                return Err(ClipboardFailure::Unavailable);
            }
        }
        tokio::task::spawn_blocking(move || objc2::rc::autoreleasepool(|_| work()))
            .await
            .expect("invariant: using the clipboard does not panic")
    }
}

impl Clipboard for MacClipboard {
    async fn read(&mut self) -> Result<ClipboardItem, ClipboardFailure> {
        self.run(read).await
    }

    async fn write(&mut self, item: ClipboardItem) -> Result<(), ClipboardFailure> {
        self.run(move || write(&item)).await
    }
}
