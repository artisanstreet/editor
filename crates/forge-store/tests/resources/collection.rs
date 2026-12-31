use super::*;

#[test]
fn a_capture_created_after_reading_thread_ids_survives_collection() {
    let folder = tempfile::tempdir().unwrap();
    let old = folder.path().join("orphan/item/picture");
    let first = folder.path().join("new/item/picture");
    keep(&old, b"stale").unwrap();
    let removed = gc(folder.path(), || {
        let ids = HashSet::new();
        keep(&first, b"new capture")?;
        Ok(ids)
    })
    .unwrap();
    assert_eq!(removed, 1);
    assert!(!old.exists());
    assert_eq!(fs::read(first).unwrap(), b"new capture");
}
