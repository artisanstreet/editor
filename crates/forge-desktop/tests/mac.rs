use artisan_api::desktop::Support;

#[tokio::test]
async fn installing_or_removing_the_mac_helper_changes_the_setup_offer_without_launching_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("Artisan Screen");
    assert_eq!(super::mac_support(&path).await, Support::MacSetupRequired);
    tokio::fs::write(&path, []).await.unwrap();
    assert_eq!(super::mac_support(&path).await, Support::Mac);
    tokio::fs::remove_file(&path).await.unwrap();
    assert_eq!(super::mac_support(&path).await, Support::MacSetupRequired);
}
