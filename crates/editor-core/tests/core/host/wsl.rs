use editor_core::client::ForgeFault;
use editor_core::{
    ConnectionStatus, HostConfig, HostId, HostKind, Outage, Problem, WslMachine, WslRecovery,
    WslStatus,
};
use test_support::editor::core::{connect, test_core};

fn offline(fault: ForgeFault) -> ConnectionStatus {
    ConnectionStatus::Offline {
        attempt: 1,
        reason: Problem::new("Lost the connection to Forge."),
        fault: Some(fault),
    }
}

fn distro(machine: WslMachine, recovery: WslRecovery) -> WslStatus {
    WslStatus {
        distro: "Ubuntu".into(),
        machine,
        recovery,
    }
}

fn outage(address: &str, status: ConnectionStatus, wsl: Option<WslStatus>) -> Option<Outage> {
    let directory = tempfile::tempdir().expect("create a test data folder");
    let mut core = test_core(directory.path());
    let config = HostConfig {
        id: HostId("machine".into()),
        name: "studio-pc".into(),
        address: address.into(),
        fingerprint: "0".repeat(64),
        kind: HostKind::Remote,
    };
    connect(&mut core, &config);
    let host = core.host_mut(&config.id).expect("the machine is connected");
    host.status = status;
    host.wsl = wsl;
    host.outage()
}

#[test]
fn each_way_a_forge_goes_quiet_is_named_for_what_actually_failed() {
    let hung_since = std::time::Instant::now();
    let cases = [
        (
            "a WSL distro that stops answering is hung, even though only Forge timed out",
            outage(
                "127.0.0.1:1",
                offline(ForgeFault::Unresponsive),
                Some(distro(
                    WslMachine::Hung { since: hung_since },
                    WslRecovery::Idle,
                )),
            ),
            Some(Outage::WslHung {
                distro: "Ubuntu".into(),
            }),
        ),
        (
            "a distro being restarted still reads as hung until it answers",
            outage(
                "127.0.0.1:1",
                offline(ForgeFault::Unreachable),
                Some(distro(WslMachine::Running, WslRecovery::Restarting)),
            ),
            Some(Outage::WslHung {
                distro: "Ubuntu".into(),
            }),
        ),
        (
            "a stopped distro",
            outage(
                "127.0.0.1:1",
                offline(ForgeFault::Unreachable),
                Some(distro(WslMachine::Stopped, WslRecovery::Starting)),
            ),
            Some(Outage::WslStopped {
                distro: "Ubuntu".into(),
            }),
        ),
        (
            "a running distro whose Forge refuses connections",
            outage(
                "127.0.0.1:1",
                offline(ForgeFault::Unreachable),
                Some(distro(WslMachine::Running, WslRecovery::Idle)),
            ),
            Some(Outage::ForgeStopped { restarting: true }),
        ),
        (
            "a running distro whose Forge accepts but never answers",
            outage(
                "127.0.0.1:1",
                offline(ForgeFault::Unresponsive),
                Some(distro(WslMachine::Running, WslRecovery::Idle)),
            ),
            Some(Outage::ForgeStalled),
        ),
        (
            "a machine elsewhere that can't be reached",
            outage("10.255.255.1:47900", offline(ForgeFault::Unreachable), None),
            Some(Outage::MachineOffline {
                machine: "studio-pc".into(),
            }),
        ),
        (
            "a credential Forge no longer accepts",
            outage(
                "10.255.255.1:47900",
                offline(ForgeFault::Unauthorized),
                None,
            ),
            Some(Outage::Unauthorized),
        ),
        (
            "a live Forge",
            outage(
                "127.0.0.1:1",
                ConnectionStatus::Live,
                Some(distro(WslMachine::Running, WslRecovery::Idle)),
            ),
            None,
        ),
    ];
    for (case, found, expected) in cases {
        assert_eq!(found, expected, "{case}");
    }
}

#[test]
fn a_forge_is_only_called_restarting_while_artisan_is_restarting_it() {
    let cases = [
        (
            "a running distro whose Forge answers with something unreadable is not restarted",
            outage(
                "127.0.0.1:1",
                offline(ForgeFault::Unreadable),
                Some(distro(WslMachine::Running, WslRecovery::Idle)),
            ),
            Some(Outage::ForgeStopped { restarting: false }),
        ),
        (
            "a running distro whose Forge is being started again",
            outage(
                "127.0.0.1:1",
                offline(ForgeFault::Unreadable),
                Some(distro(WslMachine::Running, WslRecovery::Starting)),
            ),
            Some(Outage::ForgeStopped { restarting: true }),
        ),
    ];
    for (case, found, expected) in cases {
        assert_eq!(found, expected, "{case}");
    }
}
