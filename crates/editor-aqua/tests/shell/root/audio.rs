use super::RootViews;
use crate::core::{EditorFiles, Screen};
use crate::shell::application::SectionViews;
use crate::shell::host::{Shell, ShellResources};
use aqua::prelude::{ObservedWindowState, WindowOptions};
use editor_audio::PlaybackState;
use std::{path::Path, time::Duration};
use test_support::editor::{core::StubbedHost, forge::empty_state, shell::window_id};
use test_support::wait::{LIVENESS, wait_for};

#[test]
#[ignore = "requires an audio output device"]
fn leaving_a_thread_silences_its_player_even_when_rows_still_hold_it() {
    let stub = StubbedHost::start(empty_state(), axum::Router::new());
    let mut resources = ShellResources::new(1.0).unwrap();
    let (mut shell, _) = Shell::new(
        EditorFiles {
            dir: stub.directory.path().to_owned(),
        },
        resources.images.clone(),
    );
    shell.core = stub.core;
    shell.core.set_image_assets(resources.images.clone());
    let thread = artisan_api::ThreadId::from("listening");
    let screen = Screen::Thread {
        host: stub.host.clone(),
        thread: thread.clone(),
    };
    shell.navigate(screen.clone());
    shell.entry.sync(&shell.core);
    let workspace = shell.entry.workspace_mut().unwrap();
    workspace
        .conversation
        .open_thread(&mut shell.core, stub.host, thread);
    workspace.sync_composer(&shell.core, &mut resources.ui);
    let window = ObservedWindowState::new(
        window_id(),
        "Audio".into(),
        WindowOptions::default().inner_size,
    );
    resources.ui.set_viewport(800.0, 600.0, 1.0);
    let mut views = RootViews::default();
    let mut render = |shell: &mut Shell| {
        let element = views.build(shell, &mut resources.ui, &window).unwrap();
        drop(element);
        views
            .media_views
            .media
            .as_ref()
            .map(|media| media.player.clone())
    };
    let player = render(&mut shell).unwrap();
    let bytes = test_support::audio::wav(1, 8_000, &vec![0; 80_000]);
    player.play_bytes_at(Path::new("clip.wav"), bytes.into(), Duration::ZERO);
    let started = wait_for("audio playback", LIVENESS, || {
        let state = player.snapshot().state;
        (state != PlaybackState::Loading).then_some(state)
    });
    assert_eq!(started, PlaybackState::Playing);
    assert_eq!(
        render(&mut shell).unwrap().snapshot().state,
        PlaybackState::Playing
    );
    shell.navigate(Screen::Home);
    assert!(render(&mut shell).is_none());
    assert_eq!(player.snapshot().state, PlaybackState::Paused);
    shell.navigate(screen);
    assert_eq!(
        render(&mut shell).unwrap().snapshot().state,
        PlaybackState::Idle
    );
    assert_eq!(player.snapshot().state, PlaybackState::Paused);
}
