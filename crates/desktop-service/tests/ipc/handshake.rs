use super::{Greeting, HandshakeError, Protocol, Protocols};

fn speaks(oldest: u16, newest: u16, version: &str) -> Greeting {
    Greeting {
        protocols: Protocols {
            oldest: Protocol(oldest),
            newest: Protocol(newest),
        },
        version: version.to_owned(),
    }
}

#[test]
fn a_newer_forge_and_an_older_service_settle_on_the_older_protocol() {
    let service = speaks(1, 1, "0.0.5");
    let forge = speaks(1, 3, "0.0.9");
    let met = forge.meet(service.clone()).expect("compatible");
    assert_eq!(met.protocol, Protocol(1));
    assert_eq!(met.version, "0.0.5");
    assert_eq!(
        service.meet(forge).expect("compatible").protocol,
        Protocol(1)
    );
}

#[test]
fn versions_without_overlap_are_told_apart_from_a_broken_connection() {
    assert!(matches!(
        speaks(2, 3, "0.1.0").meet(speaks(1, 1, "0.0.5")),
        Err(HandshakeError::Version { .. })
    ));
}
