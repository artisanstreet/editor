pub mod account;
pub mod core;
#[cfg(feature = "desktop")]
pub mod desktop;
pub mod forge;
pub mod media;
pub mod wake;
pub mod wsl;

#[cfg(feature = "editor")]
pub mod rich;
#[cfg(feature = "editor")]
pub mod rows;
#[cfg(feature = "editor")]
pub mod ui;

#[cfg(feature = "shell")]
pub mod shell;

pub fn painted_texts(app: &aqua::UiApp) -> Vec<String> {
    app.tree()
        .traverse()
        .into_iter()
        .filter_map(|node| {
            let aqua_ui::tree::NodeKind::Text(content) = &app.tree().get(node)?.kind else {
                return None;
            };
            Some(content.text().to_owned())
        })
        .collect()
}

#[track_caller]
pub fn tab_to_viewport(app: &mut aqua::UiApp, viewport: aqua::prelude::NodeId) {
    use aqua::prelude::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    let painted = |app: &mut aqua::UiApp| {
        app.tree_mut()
            .emit_scene()
            .into_iter()
            .filter(|(owner, _)| *owner == viewport)
            .count()
    };
    let resting = painted(app);
    let tab = KeyEvent {
        key: Key::Named(NamedKey::Tab),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    for _ in 0..8 {
        if app.tree().focused() == Some(viewport) {
            break;
        }
        app.handle_input(&InputEvent::KeyDown(tab));
        app.handle_input(&InputEvent::KeyUp(tab));
    }
    assert_eq!(
        app.tree().focused(),
        Some(viewport),
        "Tab must reach the viewport"
    );
    app.build_frame().expect("paint a focused viewport");
    assert!(
        painted(app) > resting,
        "keyboard focus paints an indicator around the viewport"
    );
}
