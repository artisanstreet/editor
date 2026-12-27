use super::{ParticipantId, Viewers, watch};

#[tokio::test]
async fn a_capture_cannot_reopen_a_departed_viewer_or_overwrite_a_new_session() {
    let viewer = ParticipantId::new(1);
    let (count, reported) = watch::channel(0);
    let mut viewers = Viewers {
        canvases: std::collections::BTreeMap::new(),
        count,
    };
    let old = viewers.reserve(viewer);
    let mut pending = old.lock().await;
    viewers.forget(viewer);
    assert!(viewers.canvases.is_empty());
    assert_eq!(*reported.borrow(), 0);
    let replacement = viewers.reserve(viewer);
    *replacement.lock().await = Some("new");
    *pending = Some("old");
    drop(pending);
    assert_eq!(*reported.borrow(), 1);
    assert_eq!(*viewers.reserve(viewer).lock().await, Some("new"));
    viewers.forget(viewer);
    assert!(viewers.canvases.is_empty());
    assert_eq!(*reported.borrow(), 0);
}

#[tokio::test]
async fn an_oversized_clipboard_answer_is_refused_and_the_next_helper_reply_is_delivered() {
    use super::{
        Answer, ClipboardContent, ClipboardFailure, Envelope, FromHelper, HelperError,
        PICTURE_LIMIT, ReceiveError, mpsc, receive_bytes, write,
    };
    use artisan_api::desktop::shared::ClipboardText;
    let (tx, rx) = mpsc::channel(2);
    let text = ClipboardText::try_from("\u{b}".repeat(700_000)).expect("within the raw text limit");
    let next = FromHelper::Answer {
        id: 9,
        answer: Answer::Forgotten,
    };
    for message in [
        FromHelper::Answer {
            id: 8,
            answer: Answer::Clipped(Ok(Some(ClipboardContent::Text(text)))),
        },
        next.clone(),
    ] {
        tx.try_send(Envelope::new(message))
            .expect("queue an answer");
    }
    drop(tx);
    let mut bytes = Vec::new();
    assert!(matches!(
        write(&mut bytes, rx).await,
        HelperError::Receive(ReceiveError::Closed)
    ));
    let mut reader = bytes.as_slice();
    for expected in [
        FromHelper::Answer {
            id: 8,
            answer: Answer::Clipped(Err(ClipboardFailure::TooLarge)),
        },
        next,
    ] {
        let frame = receive_bytes(&mut reader, PICTURE_LIMIT)
            .await
            .expect("each request gets a reply");
        assert_eq!(
            Envelope::<FromHelper>::decode(&frame)
                .expect("read the reply")
                .message,
            expected
        );
    }
}
