use editor_core::{EditorFiles, HostConfig};
use std::sync::Barrier;

fn encoded(identities: &editor_core::hosts::Identities) -> [String; 2] {
    [&identities.classical, &identities.ml_dsa]
        .map(|identity| serde_json::to_string(identity).expect("identity encodes"))
}

fn host(id: &str) -> HostConfig {
    HostConfig {
        name: id.to_owned(),
        ..test_support::editor::core::remote_host(id)
    }
}

#[test]
fn concurrent_first_launches_agree_on_the_stored_identity() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let launches = 8;
    let barrier = Barrier::new(launches);
    let identities: Vec<[String; 2]> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..launches)
            .map(|_| {
                scope.spawn(|| {
                    let files = EditorFiles {
                        dir: directory.path().to_owned(),
                    };
                    barrier.wait();
                    let identities = files.identities().expect("identities open");
                    encoded(&identities)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("launch thread"))
            .collect()
    });
    let stored = encoded(
        &EditorFiles {
            dir: directory.path().to_owned(),
        }
        .identities()
        .expect("stored identities"),
    );
    for identity in identities {
        assert_eq!(
            identity, stored,
            "a launch kept using an identity that lost the race to disk"
        );
    }
}

#[test]
fn two_editors_adding_hosts_keep_both_pairings() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let first = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let second = first.clone();
    let stale = second.hosts().expect("hosts read");
    first
        .update_hosts(|file| file.hosts.push(host("first")))
        .expect("first save");
    second
        .update_hosts(|file| {
            assert_eq!(stale.hosts, <[HostConfig; 0]>::default());
            file.hosts.push(host("second"));
        })
        .expect("second save");
    let saved: Vec<_> = first
        .hosts()
        .expect("hosts read")
        .hosts
        .into_iter()
        .map(|config| config.id.0)
        .collect();
    assert_eq!(saved, ["first", "second"]);
}

#[test]
fn an_unreadable_hosts_file_is_never_replaced() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let path = directory.path().join("hosts.json");
    std::fs::write(&path, b"{\"hosts\": [ truncated").expect("seed hosts.json");
    files
        .update_hosts(|file| file.hosts.push(host("new")))
        .expect_err("an unreadable hosts.json refuses changes");
    assert_eq!(
        std::fs::read(&path).expect("hosts.json still exists"),
        b"{\"hosts\": [ truncated"
    );
}

#[test]
fn local_addresses_are_recognised_in_any_spelling() {
    for address in [
        "localhost:4800",
        "LOCALHOST:4800",
        "LocalHost:4800",
        "127.0.0.1:4800",
        "127.8.9.10:4800",
        "[::1]:4800",
    ] {
        assert!(
            editor_core::hosts::is_loopback(address),
            "{address} is this machine"
        );
    }
    for address in [
        "192.168.1.20:4800",
        "[2001:db8::1]:4800",
        "localhost.example.com:4800",
        "forge.local:4800",
    ] {
        assert!(
            !editor_core::hosts::is_loopback(address),
            "{address} is another machine"
        );
    }
}
