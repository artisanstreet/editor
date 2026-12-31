use super::Workspace;
use crate::composer::persistence::DraftSessions;
use crate::composer::shelf::DraftKeeper;
use crate::shell::selection::SelectionAllocator;
use aqua_ui::element::Container;
use test_support::editor::ui::{mounted, node_with_key};

#[test]
fn a_prompt_replaced_between_frames_keeps_typing_in_the_composer() {
    let folder = tempfile::tempdir().unwrap();
    let core = test_support::editor::core::test_core(folder.path());
    let drafts = DraftSessions::open(&core.files().dir, DraftKeeper::ThisComputer);
    let (mut workspace, _) = Workspace::new(
        &core,
        None,
        SelectionAllocator::default().workspace(),
        drafts,
    );
    let card = |sending| {
        let key = if sending {
            "composer-pending-prompt"
        } else {
            "composer-prompt"
        };
        Container::column()
            .child(Container::new().build().with_key(key).focusable(!sending))
            .child(
                Container::new()
                    .build()
                    .with_key("attachment")
                    .focusable(true),
            )
            .build()
            .with_key("composer")
    };
    let mut ui = mounted(700.0, 300.0, card(false));
    assert!(ui.focus_key("composer-prompt"));
    workspace.sync_editor_ui(&mut ui, false);
    ui.refresh(vec![card(true)]).unwrap();
    ui.refresh(vec![card(false)]).unwrap();
    workspace.sync_editor_ui(&mut ui, false);
    assert_eq!(
        ui.tree().focused(),
        Some(node_with_key(&ui, "composer-prompt"))
    );
    assert!(ui.focus_key("attachment"));
    workspace.sync_editor_ui(&mut ui, false);
    assert_eq!(ui.tree().focused(), Some(node_with_key(&ui, "attachment")));
}
