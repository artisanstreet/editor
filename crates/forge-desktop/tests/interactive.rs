use super::{Backend, Desktop, Platform, Size, Update};
use artisan_api::{
    DeviceId,
    desktop::{Failure, Frame, Input, Keyboard, Poll, Quality, Reply},
};

struct Invited;
static ALLOW: tokio::sync::Notify = tokio::sync::Notify::const_new();

impl Platform for Invited {
    async fn approve(owner: DeviceId) -> Result<Self, Failure> {
        if owner.as_str() == "unanswered" {
            let _pending = Pending;
            return std::future::pending().await;
        }
        ALLOW.notified().await;
        Ok(Self)
    }
    fn active(&mut self) -> Result<(), Failure> {
        Ok(())
    }
    fn update(
        &mut self,
        _capture: bool,
        input: Vec<Input>,
    ) -> impl Future<Output = Result<Update, Failure>> + Send {
        let text = input.into_iter().find_map(|event| {
            if let Input::WriteClipboard { text } = event {
                Some(text)
            } else {
                None
            }
        });
        std::future::ready(Ok(Update::Input(Size::new(1, 1).expect("display"), text)))
    }
    fn stop(self) -> impl Future<Output = ()> + Send {
        std::future::ready(())
    }
}

fn attempt() -> Poll {
    Poll {
        capture: true,
        keyboard: Keyboard::Native,
        quality: Quality::Clarity,
        mbps: None,
        events: vec![Input::WriteClipboard {
            text: "from the viewer".into(),
        }],
    }
}

#[tokio::test(start_paused = true)]
async fn the_poll_that_receives_approval_cannot_inject_preapproval_input() {
    let owner = DeviceId::new();
    let mut host = Desktop::<Invited>::open(&owner).expect("prompt");
    assert!(matches!(
        host.exchange(&owner, attempt()).await,
        Ok(Reply::AwaitingApproval)
    ));
    ALLOW.notify_one();
    assert!(matches!(
        host.exchange(&owner, attempt()).await,
        Ok(Reply::Frame(Frame {
            clipboard: None,
            ..
        }))
    ));
    assert!(
        matches!(host.exchange(&owner,attempt()).await,Ok(Reply::Frame(Frame{clipboard:Some(text),..})) if text=="from the viewer")
    );
    host.stop(&owner).await;
}

struct Pending;
static PROMPT_CLOSED: tokio::sync::Notify = tokio::sync::Notify::const_new();

impl Drop for Pending {
    fn drop(&mut self) {
        PROMPT_CLOSED.notify_one();
    }
}

#[tokio::test(start_paused = true)]
async fn the_approval_prompt_closes_at_its_deadline_without_a_viewer_poll() {
    let owner = DeviceId::from("unanswered");
    let mut host = Desktop::<Invited>::open(&owner).expect("prompt");
    assert!(matches!(
        host.exchange(&owner, attempt()).await,
        Ok(Reply::AwaitingApproval)
    ));
    tokio::time::advance(super::PROMPT_LIFETIME).await;
    tokio::time::timeout(super::PROBE, PROMPT_CLOSED.notified())
        .await
        .expect("the host dismissed the idle prompt");
    assert!(matches!(
        host.exchange(&owner, attempt()).await,
        Err(Failure::ApprovalExpired)
    ));
    host.stop(&owner).await;
}
