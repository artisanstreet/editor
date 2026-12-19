use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_disabled_skills_setting_keeps_skills_out_instead_of_enabling_them() {
    let fixture = fixture(Arc::new(|_turn, _io| Box::pin(async { Outcome::done() }))).await;
    let hub = &fixture.hub;
    write_skill(
        &hub.extensions().skills_dir(),
        "review",
        "Reviews the diff.",
    );
    hub.extensions()
        .set_skill_enabled("local.review", false)
        .await
        .unwrap();
    hub.store()
        .set_setting(
            extensions::DISABLED_SKILLS_KEY.to_owned(),
            serde_json::json!({ "local.review": true }),
        )
        .await
        .unwrap();

    let refused = hub
        .extensions()
        .reconcile_skills()
        .await
        .expect_err("a damaged setting is reported, not read as no skills turned off");
    assert!(
        matches!(
            refused,
            ReconcileSkillsError::Customisation(
                extensions::SkillCustomisationError::DisabledSkills(_)
            )
        ),
        "the failure names the setting: {}",
        diagnostics::chain(&refused)
    );
    assert_eq!(
        claude_skills(hub),
        ["artisan-editor -> artisan-editor"],
        "the skill the user turned off stays out of the engine"
    );
}

const OVERTAKEN: Duration = Duration::from_millis(250);

struct HeldHomes {
    release: std::sync::mpsc::Sender<()>,
    holder: tokio::task::JoinHandle<()>,
}

impl HeldHomes {
    async fn take(hub: &Hub) -> Self {
        let owner = hub.clone();
        let (held, acquired) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let holder = tokio::task::spawn_blocking(move || {
            let _homes = owner.extensions().homes_lock().unwrap();
            held.send(()).unwrap();
            released.recv().unwrap();
        });
        acquired.await.unwrap();
        Self { release, holder }
    }

    async fn release(self) {
        self.release.send(()).unwrap();
        self.holder.await.unwrap();
    }
}

async fn hub_with_review_turned_off(fixture: &Fixture) -> &Hub {
    let hub = &fixture.hub;
    write_skill(
        &hub.extensions().skills_dir(),
        "review",
        "Reviews the diff.",
    );
    hub.extensions()
        .set_skill_enabled("local.review", false)
        .await
        .unwrap();
    assert_eq!(claude_skills(hub), ["artisan-editor -> artisan-editor"]);
    hub
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_waiting_for_the_homes_keeps_a_skill_turned_on_meanwhile() {
    let fixture = fixture(Arc::new(|_turn, _io| Box::pin(async { Outcome::done() }))).await;
    let hub = hub_with_review_turned_off(&fixture).await;
    let homes = HeldHomes::take(hub).await;
    let extensions = hub.extensions().clone();
    let mut sync = tokio::spawn(async move { extensions.reconcile_skills().await });
    tokio::time::timeout(OVERTAKEN, &mut sync)
        .await
        .expect_err("the sync waits for the homes");

    hub.store()
        .set_skill_enabled("local.review".to_owned(), true)
        .await
        .unwrap();
    homes.release().await;
    sync.await.unwrap().unwrap();

    assert_eq!(
        claude_skills(hub),
        ["artisan-editor -> artisan-editor", "review -> review"],
        "the sync applies the newest choice"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_engine_launch_waiting_for_the_homes_keeps_a_skill_turned_on_meanwhile() {
    let fixture = fixture(Arc::new(|_turn, io| {
        Box::pin(async move {
            io.emit(reply("m1", "done")).await;
            Outcome::done()
        })
    }))
    .await;
    let hub = hub_with_review_turned_off(&fixture).await;
    hub.store()
        .save_prompt_version(0, "Be brief.".to_owned())
        .await
        .unwrap()
        .unwrap();
    let homes = HeldHomes::take(hub).await;
    hub.send_message(&fixture.thread_id, message("go"))
        .await
        .unwrap();
    tokio::time::timeout(OVERTAKEN, fixture.settled())
        .await
        .expect_err("the launch waits for the homes");

    hub.store()
        .set_skill_enabled("local.review".to_owned(), true)
        .await
        .unwrap();
    homes.release().await;
    fixture.settled().await;

    assert_eq!(
        claude_skills(hub),
        ["artisan-editor -> artisan-editor", "review -> review"],
        "the engine starts with the newest choice"
    );
}
