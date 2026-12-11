use super::*;
use crate::endpoint::EndpointKind;
use std::sync::{Arc, Mutex};

const RELAY: &str = "wss://relay.example.invalid";

fn endpoint(kind: EndpointKind, address: &str) -> Endpoint {
    Endpoint {
        kind,
        address: address.parse().expect("test address parses"),
        port: 47_910,
    }
}

fn direct(kind: EndpointKind, address: &str) -> Carrier {
    Carrier::Direct {
        endpoint: endpoint(kind, address),
    }
}

fn relay() -> Carrier {
    Carrier::Relay {
        base_url: RELAY.to_owned(),
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    Answers(Duration),
    Refuses(Duration),
    Hangs,
}

#[derive(Clone, Default)]
struct Network {
    dialed: Arc<Mutex<Vec<(Carrier, Duration)>>>,
}

impl Network {
    fn dial(
        &self,
        start: tokio::time::Instant,
        outcome: impl Fn(&Carrier) -> Outcome,
    ) -> impl FnMut(Carrier) -> futures::future::BoxFuture<'static, Result<&'static str, &'static str>>
    {
        let dialed = Arc::clone(&self.dialed);
        move |carrier| {
            let behaviour = outcome(&carrier);
            dialed
                .lock()
                .expect("test lock")
                .push((carrier, start.elapsed()));
            Box::pin(async move {
                match behaviour {
                    Outcome::Answers(after) => {
                        tokio::time::sleep(after).await;
                        Ok("connected")
                    }
                    Outcome::Refuses(after) => {
                        tokio::time::sleep(after).await;
                        Err("refused")
                    }
                    Outcome::Hangs => std::future::pending().await,
                }
            })
        }
    }

    fn dialed(&self) -> Vec<(Carrier, Duration)> {
        self.dialed.lock().expect("test lock").clone()
    }
}

#[test]
fn the_ladder_tries_lan_then_overlay_then_public_and_keeps_the_relay_for_last() {
    let endpoints = [
        endpoint(EndpointKind::Public, "203.0.114.7"),
        endpoint(EndpointKind::Overlay, "100.101.102.103"),
        endpoint(EndpointKind::Lan, "192.168.0.49"),
        endpoint(EndpointKind::Lan, "192.168.0.49"),
    ];

    assert_eq!(
        ladder(&endpoints, Some(RELAY)),
        [
            Attempt {
                carrier: direct(EndpointKind::Lan, "192.168.0.49"),
                after: Duration::ZERO,
            },
            Attempt {
                carrier: direct(EndpointKind::Overlay, "100.101.102.103"),
                after: DIRECT_STAGGER,
            },
            Attempt {
                carrier: direct(EndpointKind::Public, "203.0.114.7"),
                after: DIRECT_STAGGER * 2,
            },
            Attempt {
                carrier: relay(),
                after: RELAY_AFTER,
            },
        ]
    );
}

#[test]
fn a_machine_without_direct_addresses_goes_straight_to_the_relay() {
    assert_eq!(
        ladder(&[], Some(RELAY)),
        [Attempt {
            carrier: relay(),
            after: Duration::ZERO,
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn a_lan_answer_wins_without_ever_dialing_the_relay() {
    let network = Network::default();
    let start = tokio::time::Instant::now();
    let attempts = ladder(&[endpoint(EndpointKind::Lan, "192.168.0.49")], Some(RELAY));

    let won = race(
        attempts,
        network.dial(start, |_| Outcome::Answers(Duration::from_millis(30))),
    )
    .await
    .expect("the LAN path answers");

    assert_eq!(
        won,
        (direct(EndpointKind::Lan, "192.168.0.49"), "connected")
    );
    assert_eq!(
        network.dialed(),
        [(direct(EndpointKind::Lan, "192.168.0.49"), Duration::ZERO)]
    );
}

#[tokio::test(start_paused = true)]
async fn refused_direct_paths_hand_over_to_the_relay_at_once() {
    let network = Network::default();
    let start = tokio::time::Instant::now();
    let attempts = ladder(
        &[
            endpoint(EndpointKind::Lan, "192.168.0.49"),
            endpoint(EndpointKind::Overlay, "100.101.102.103"),
        ],
        Some(RELAY),
    );

    let won = race(
        attempts,
        network.dial(start, |carrier| match carrier {
            Carrier::Direct { .. } => Outcome::Refuses(Duration::from_millis(5)),
            Carrier::Relay { .. } | Carrier::Punched { .. } => {
                Outcome::Answers(Duration::from_millis(40))
            }
        }),
    )
    .await
    .expect("the relay answers");

    assert_eq!(won, (relay(), "connected"));
    assert_eq!(
        network.dialed(),
        [
            (direct(EndpointKind::Lan, "192.168.0.49"), Duration::ZERO),
            (
                direct(EndpointKind::Overlay, "100.101.102.103"),
                Duration::from_millis(5)
            ),
            (relay(), Duration::from_millis(10)),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_silent_lan_address_holds_the_relay_back_only_until_its_turn() {
    let network = Network::default();
    let start = tokio::time::Instant::now();
    let attempts = ladder(&[endpoint(EndpointKind::Lan, "192.168.0.49")], Some(RELAY));

    let won = race(
        attempts,
        network.dial(start, |carrier| match carrier {
            Carrier::Direct { .. } => Outcome::Hangs,
            Carrier::Relay { .. } | Carrier::Punched { .. } => {
                Outcome::Answers(Duration::from_millis(40))
            }
        }),
    )
    .await
    .expect("the relay answers");

    assert_eq!(won, (relay(), "connected"));
    assert_eq!(start.elapsed(), RELAY_AFTER + Duration::from_millis(40));
}

#[tokio::test(start_paused = true)]
async fn a_slow_lan_path_still_beats_the_relay_when_it_answers_first() {
    let network = Network::default();
    let start = tokio::time::Instant::now();
    let attempts = ladder(&[endpoint(EndpointKind::Lan, "192.168.0.49")], Some(RELAY));

    let won = race(
        attempts,
        network.dial(start, |carrier| match carrier {
            Carrier::Direct { .. } => Outcome::Answers(Duration::from_millis(1_600)),
            Carrier::Relay { .. } | Carrier::Punched { .. } => {
                Outcome::Answers(Duration::from_millis(400))
            }
        }),
    )
    .await
    .expect("a path answers");

    assert_eq!(
        won,
        (direct(EndpointKind::Lan, "192.168.0.49"), "connected")
    );
}

#[tokio::test(start_paused = true)]
async fn when_every_path_fails_each_failure_is_reported() {
    let network = Network::default();
    let start = tokio::time::Instant::now();
    let attempts = ladder(&[endpoint(EndpointKind::Lan, "192.168.0.49")], Some(RELAY));

    let failures = race(
        attempts,
        network.dial(start, |_| Outcome::Refuses(Duration::from_millis(5))),
    )
    .await
    .expect_err("nothing answers");

    let carriers: Vec<Carrier> = failures.into_iter().map(|failed| failed.carrier).collect();
    assert_eq!(
        carriers,
        [direct(EndpointKind::Lan, "192.168.0.49"), relay()]
    );
}
