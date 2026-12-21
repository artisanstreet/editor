use super::*;

fn free() -> SocketAddr {
    TcpListener::bind(loopback(0))
        .unwrap()
        .local_addr()
        .unwrap()
}

#[test]
fn a_second_forge_takes_the_other_address_and_a_configured_one_refuses() {
    let taken = TcpListener::bind(loopback(0)).unwrap();
    let first = taken.local_addr().unwrap();
    let second = free();

    let bound = ForgeListen::FirstFree { first, second }.bind().unwrap();
    assert_eq!(bound.local_addr().unwrap(), second);

    let refused = ForgeListen::At(first).bind().unwrap_err();
    assert_eq!(refused.source.kind(), std::io::ErrorKind::AddrInUse);
}

#[test]
fn a_forge_that_moved_tries_its_last_address_first_unless_one_is_configured() {
    let data = tempfile::tempdir().unwrap();
    assert_eq!(forge_listen(data.path()).unwrap().expected(), PREFERRED);

    Listening {
        pid: 1,
        address: FALLBACK,
    }
    .record(data.path())
    .unwrap();
    assert_eq!(
        forge_listen(data.path()).unwrap(),
        ForgeListen::FirstFree {
            first: FALLBACK,
            second: PREFERRED
        }
    );

    std::fs::write(
        data.path().join("config.json"),
        r#"{"listen":"127.0.0.1:5000"}"#,
    )
    .unwrap();
    assert_eq!(
        forge_listen(data.path()).unwrap(),
        ForgeListen::At(loopback(5000))
    );
}

#[test]
fn an_address_outside_the_automatic_pair_is_not_remembered() {
    assert_eq!(
        ForgeListen::automatic(Some(loopback(5000))).expected(),
        PREFERRED
    );
}
