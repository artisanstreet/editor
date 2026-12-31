use editor_aqua::core::client::{ForgeFault, Outdated};
use editor_aqua::core::{
    ConnectionStatus, Core, DraggedThread, HostConfig, HostId, HostKind, Problem, Screen,
};
use editor_aqua::sidebar::controller::Sidebar;
use editor_aqua::sidebar::machines::offline_line;
use editor_aqua::sidebar::view::{ViewAction, dispatch};
use test_support::editor::core::{connect, test_core};

fn offline_machine(
    directory: &std::path::Path,
    address: &str,
    fault: ForgeFault,
) -> (Core, HostId) {
    let mut core = test_core(directory);
    let config = HostConfig {
        id: HostId("machine".into()),
        name: "Studio".into(),
        address: address.into(),
        fingerprint: "0".repeat(64).into(),
        kind: HostKind::Remote,
    };
    connect(&mut core, &config);
    let host = core.host_mut(&config.id).expect("the machine is connected");
    host.status = ConnectionStatus::Offline {
        attempt: 1,
        reason: Problem::new("Lost the connection to Forge."),
        fault: Some(fault),
    };
    (core, config.id)
}

fn heading(address: &str, fault: ForgeFault) -> String {
    let directory = tempfile::tempdir().expect("create a test data folder");
    let (core, id) = offline_machine(directory.path(), address, fault);
    offline_line(core.host(&id).expect("the machine is connected"))
}

#[test]
fn a_greyed_machine_is_headed_by_what_actually_keeps_it_away() {
    let cases = [
        (
            "10.255.255.1:47900",
            ForgeFault::Unreachable,
            "Studio is offline",
        ),
        (
            "10.255.255.1:47900",
            ForgeFault::Unauthorized,
            "Studio needs pairing again",
        ),
        (
            "10.255.255.1:47900",
            ForgeFault::Incompatible(Outdated::Unclear),
            "Studio needs an update",
        ),
        (
            "127.0.0.1:1",
            ForgeFault::Unresponsive,
            "Studio is unavailable",
        ),
        (
            "10.255.255.1:47900",
            ForgeFault::Removed,
            "Studio was removed",
        ),
        (
            "10.255.255.1:47900",
            ForgeFault::OverQuota,
            "Studio is unavailable",
        ),
    ];
    for (address, fault, expected) in cases {
        assert_eq!(heading(address, fault), expected, "{fault:?} at {address}");
    }
}

#[test]
fn an_offline_machines_threads_cannot_be_dragged_into_projects_its_forge_cannot_hear() {
    let directory = tempfile::tempdir().expect("create a test data folder");
    let (mut core, id) = offline_machine(
        directory.path(),
        "10.255.255.1:47900",
        ForgeFault::Unreachable,
    );
    let thread = artisan_api::ThreadId::from("cached");
    core.navigate(Screen::Thread {
        host: id.clone(),
        thread: thread.clone(),
    });
    let instance = core.host(&id).expect("the machine is connected").instance();
    let mut sidebar = Sidebar::new();
    sidebar.sync(&core, 0);
    let drag = DraggedThread {
        host: id,
        thread,
        title: "Cached work".into(),
    };
    dispatch(
        &mut sidebar,
        &mut core,
        ViewAction::ThreadDragStarted {
            payload: drag.clone(),
            instance,
            offset: aqua_core::Point::new(1.0, 2.0),
        },
    );
    assert!(sidebar.drain_effects().is_empty(), "no drag preview");
    assert_eq!(sidebar.drag_instance(&core, &drag), None);
}
