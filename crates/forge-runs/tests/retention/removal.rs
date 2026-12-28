use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_threads_gateway_address_stops_acting_for_it() {
    let fixture = fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    fixture
        .hub
        .set_gateway("http://127.0.0.1:9/mcp/".to_owned());
    let pass = fixture.hub.gateway_pass(&fixture.thread_id).unwrap();
    let servers = pass.servers().to_vec();
    let token = servers[0].1.rsplit('/').next().unwrap().to_owned();
    let admitted = fixture
        .hub
        .gateway_caller(&token)
        .expect("the pass acts for its thread");
    assert_eq!(admitted.thread, fixture.thread_id);

    let removed = fixture
        .hub
        .store()
        .remove_inactive_threads(
            artisan_api::now() + 60_000,
            std::collections::HashSet::new(),
            8,
        )
        .await
        .unwrap();
    for thread in removed {
        fixture.hub.forget_removed_thread(thread).await;
    }

    assert!(matches!(
        fixture.hub.gateway_caller(&token),
        Err(GatewayRefusal::Unknown)
    ));
    assert!(
        admitted.ended.is_cancelled(),
        "calls admitted before the thread was removed keep acting for it"
    );
    let reissued = fixture.hub.gateway_pass(&fixture.thread_id).unwrap();
    assert_ne!(reissued.servers()[0].1, servers[0].1);
}

#[tokio::test]
async fn retention_reports_whether_cleanup_removed_or_deferred_an_old_image() {
    for pending in [false, true] {
        let fixture = fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
        let store = fixture.hub.store();
        store
            .set_setting(artisan_api::THREAD_RETENTION_DAYS_KEY.to_owned(), 7.into())
            .await
            .unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let blob = store.put_image(png.into_inner()).await.unwrap();
        let path = store.blob_path(&blob.hash).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_hours(2))
            .unwrap();
        let backup = fixture.dir.path().join("forge/forge.sqlite3.schema-1");
        if pending {
            std::fs::File::create(&backup).unwrap();
        }
        assert_eq!(fixture.hub.remove_inactive_threads().await.unwrap(), None);
        assert!(path.exists());
        fixture.clock.advance(8 * 86_400_000);
        let result = fixture.hub.remove_inactive_threads().await.unwrap();
        assert!(store.thread(&fixture.thread_id).await.unwrap().is_none());
        if pending {
            assert_eq!(
                result,
                Some(forge_store::BlobCollection::Awaits { kept: vec![backup] })
            );
            assert!(path.exists());
        } else {
            assert_eq!(result, Some(forge_store::BlobCollection::Removed(1)));
            assert!(!path.exists());
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retention_setting_that_is_not_a_number_of_days_is_reported_not_ignored() {
    let fixture = fixture(Arc::new(|_, _| Box::pin(async { Outcome::done() }))).await;
    fixture
        .hub
        .store()
        .set_setting(
            artisan_api::THREAD_RETENTION_DAYS_KEY.to_owned(),
            serde_json::json!("30"),
        )
        .await
        .unwrap();

    let removed = fixture.hub.remove_inactive_threads().await;

    assert!(
        matches!(
            &removed,
            Err(RemoveInactiveThreadsError::NotDays { kind: SettingKind::Text, value })
                if value == "\"30\""
        ),
        "{removed:?}"
    );
}
