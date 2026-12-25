use super::*;
use crate::shared::platform::Pointer;
use artisan_api::desktop::shared::Stage;

struct Still {
    first: bool,
    touched: bool,
}

impl Observer for Still {
    async fn next(&mut self) -> Result<Sight, CaptureFailure> {
        if std::mem::take(&mut self.first) {
            return Ok(Sight {
                stage: Stage::Starting,
                displays: None,
                pointer: Pointer::Hidden,
                touched: self.touched,
            });
        }
        std::future::pending().await
    }
}

#[tokio::test(start_paused = true)]
async fn a_person_is_noticed_while_nothing_else_on_the_desktop_changes() {
    let (sender, touches) = watch::channel(0);
    let mut watcher = Attentive::new(
        Still {
            first: true,
            touched: false,
        },
        Some(touches),
    );
    assert!(!watcher.next().await.expect("the desktop is seen").touched);
    sender.send_replace(1);
    assert!(watcher.next().await.expect("the person is seen").touched);
    drop(sender);
    tokio::time::timeout(std::time::Duration::from_secs(60), watcher.next())
        .await
        .expect_err("a lost service is not a person");
}

#[tokio::test(start_paused = true)]
async fn a_guess_never_overrules_what_the_service_knows() {
    let (_sender, touches) = watch::channel(0);
    for (touches, noticed) in [(Some(touches), false), (None, true)] {
        let still = Still {
            first: true,
            touched: true,
        };
        let mut watcher = Attentive::new(still, touches);
        assert_eq!(
            watcher.next().await.expect("the desktop is seen").touched,
            noticed
        );
    }
}
