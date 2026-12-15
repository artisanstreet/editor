use super::*;
use crate::tests::{forge, paired};

#[tokio::test]
async fn paired_editors_cannot_reuse_or_close_each_others_folder_sessions() {
    let (_directory, address, store) = forge().await;
    let editor = paired(&store, address, "Editor").await;
    let other = paired(&store, address, "Phone").await;
    let opened = editor
        .http()
        .post(editor.url("/fs/folders/open"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Result<Opened, Failure>>()
        .await
        .unwrap()
        .unwrap();
    let selection = Selection {
        session: opened.session,
        folder: opened
            .home
            .last()
            .map_or(FolderId::ROOT, |folder| folder.id),
    };
    let list = async |device: &crate::tests::Device| {
        device
            .http()
            .post(device.url("/fs/folders/list"))
            .json(&selection)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Result<Vec<Folder>, Failure>>()
            .await
            .unwrap()
    };
    let close = async |device: &crate::tests::Device| {
        device
            .http()
            .post(device.url("/fs/folders/close"))
            .json(&opened.session)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    };
    assert_eq!(list(&other).await.unwrap_err(), Failure::Expired);
    close(&other).await;
    list(&editor).await.unwrap();
    close(&editor).await;
    assert_eq!(list(&editor).await.unwrap_err(), Failure::Expired);
}

#[tokio::test(start_paused = true)]
async fn active_pickers_refresh_their_lease_and_abandoned_pickers_release_their_slot() {
    let home = tempfile::tempdir().unwrap();
    let sessions = Sessions::default();
    let owner = DeviceId("owner".into());
    let mut ids = Vec::new();
    for _ in 0..MAX_PER_DEVICE {
        tokio::time::advance(Duration::from_secs(1)).await;
        ids.push(
            start(&sessions, owner.clone(), home.path().to_owned())
                .await
                .unwrap()
                .session,
        );
    }
    tokio::time::advance(LIFETIME / 2).await;
    sessions.get(&owner, ids[0]).unwrap();
    let next = start(&sessions, owner.clone(), home.path().to_owned())
        .await
        .unwrap();
    assert!(matches!(
        sessions.get(&owner, ids[1]),
        Err(Failure::Expired)
    ));
    sessions.get(&owner, ids[2]).unwrap();
    tokio::time::advance(LIFETIME / 2).await;
    assert!(matches!(
        sessions.get(&owner, ids[3]),
        Err(Failure::Expired)
    ));
    sessions.get(&owner, ids[0]).unwrap();
    sessions.get(&owner, next.session).unwrap();
    start(&sessions, owner, home.path().to_owned())
        .await
        .unwrap();
}

#[tokio::test]
async fn leaving_a_folder_waiting_for_permission_allows_opening_a_sibling() {
    let home = tempfile::tempdir().unwrap();
    for child in ["Desktop", "Projects"] {
        std::fs::create_dir(home.path().join(child)).unwrap();
    }
    std::fs::create_dir(home.path().join("Projects/Editor")).unwrap();
    let sessions = Arc::new(Sessions::default());
    let owner = DeviceId("editor".into());
    let opened = start(&sessions, owner.clone(), home.path().to_owned())
        .await
        .unwrap();
    let select = |folder| Selection {
        session: opened.session,
        folder,
    };
    let entries = sessions
        .visit(
            &owner,
            select(opened.home.last().unwrap().id),
            Folders::list,
        )
        .await
        .unwrap();
    let desktop = select(entries[0].id);
    let projects = select(entries[1].id);
    let (busy, waiting) = tokio::sync::oneshot::channel();
    let (answer, prompt) = std::sync::mpsc::channel();
    let first = tokio::spawn({
        let sessions = Arc::clone(&sessions);
        let owner = owner.clone();
        async move {
            sessions
                .visit(&owner, desktop, move |tree, id| {
                    busy.send(()).unwrap();
                    prompt.recv_timeout(Duration::from_secs(10)).unwrap();
                    tree.list(id)
                })
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap();
    let listing = tokio::time::timeout(
        Duration::from_secs(5),
        sessions.visit(&owner, projects, Folders::list),
    )
    .await;
    answer.send(()).unwrap();
    first.await.unwrap().unwrap();
    let children = listing
        .expect("a permission prompt must not stall other folders")
        .unwrap();
    assert_eq!(children[0].name, "Editor");
    let selected = sessions
        .visit(&owner, select(children[0].id), Folders::resolve)
        .await
        .unwrap();
    assert_eq!(
        std::fs::canonicalize(selected).unwrap(),
        home.path().join("Projects/Editor").canonicalize().unwrap()
    );
}
