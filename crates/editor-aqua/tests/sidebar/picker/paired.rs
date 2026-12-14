use super::{Screen, Sidebar, add_this_folder, connect_live, dispatch, runtime, test_core};
use editor_aqua::{
    core::{HostKind, hosts},
    qualification::fixture::ForgeServer,
};
use std::{path::Path, time::Duration};
use test_support::wait::wait_until;

#[derive(Clone, Copy)]
enum Interface {
    Browser,
    System,
}

fn register_home(interface: Interface) {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(&directory.path().join("editor"));
    let address = "127.0.0.1:0".parse().unwrap();
    let server = runtime()
        .block_on(ForgeServer::start(directory.path().join("forge"), address))
        .unwrap();
    let invite = runtime().block_on(server.pairing_input()).unwrap();
    let config = runtime()
        .block_on(hosts::pair(
            &invite.address,
            &invite.code,
            &invite.fingerprint,
            core.identity().unwrap(),
            "Editor",
            "Studio".into(),
            HostKind::Remote,
        ))
        .unwrap();
    connect_live(&mut core, &config);
    core.navigate(Screen::NewThread {
        host: config.id.clone(),
        project: None,
    });
    let sidebar = Sidebar::new(false);
    let mut sidebar = match interface {
        Interface::Browser => sidebar,
        Interface::System => {
            sidebar.with_system_dialogs(test_support::built_binary!("editor-aqua"))
        }
    };
    sidebar.sync(&core, 0);
    sidebar.add_project(&core);
    if matches!(interface, Interface::Browser) {
        wait_until(
            "the paired computer's home",
            Duration::from_secs(15),
            || {
                sidebar.drain(&mut core, 0);
                sidebar
                    .picker
                    .as_ref()
                    .is_some_and(|picker| picker.current().is_some())
            },
        );
        let action = add_this_folder(&sidebar, &core);
        dispatch(&mut sidebar, &mut core, action);
    }
    wait_until("the selected project", Duration::from_secs(120), || {
        core.drain_with(|_, _| {});
        sidebar.drain(&mut core, 0);
        if let (Interface::System, Some(picker)) = (interface, &sidebar.picker) {
            assert!(
                picker.creating() || picker.current().is_none(),
                "the system dialog fell back to the in-app browser"
            );
        }
        sidebar.picker.is_none()
    });
    let Screen::NewThread {
        host,
        project: Some(id),
    } = core.screen()
    else {
        panic!("selecting a folder must open a new thread in the project");
    };
    assert_eq!(host, &config.id);
    let state = runtime()
        .block_on(core.host(host).unwrap().client.state())
        .unwrap();
    let project = state
        .projects
        .iter()
        .find(|project| project.id == *id)
        .unwrap();
    assert_eq!(
        Path::new(&project.path).canonicalize().unwrap(),
        std::env::home_dir().unwrap().canonicalize().unwrap(),
    );
    drop(sidebar);
    drop(core);
    runtime().block_on(server.shutdown()).unwrap();
}

#[test]
fn the_browser_registers_the_selected_computers_home() {
    register_home(Interface::Browser);
}

#[test]
#[ignore = "requires a desktop session, select the initial home folder on Studio"]
fn the_system_dialog_registers_the_forge_path_after_the_volume_is_gone() {
    diagnostics::subscribe("editor_sidebar=warn,artisan_folders=warn", std::io::stderr).unwrap();
    register_home(Interface::System);
}
