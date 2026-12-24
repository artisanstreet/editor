use desktop_service::{
    broker::{Core, HelperId, Input, LinkId, Order, Settings},
    ipc::{
        Access, Account, BrokerEvent, BrokerRefusal, BrokerReply, BrokerRequest, Endpoint,
        ForgeMessage, HelperRole, Program, ScreenSession, Seat, SessionId, SessionScene, Ticket,
        Withdrawal,
    },
};

const LINK: LinkId = LinkId::new(7);

fn owner() -> Account {
    Account::new("sander")
}

fn session(id: &str, scene: SessionScene) -> Seat {
    Seat::Showing(ScreenSession {
        id: SessionId::new(id),
        scene,
    })
}

fn active(id: &str) -> Seat {
    session(id, SessionScene::Active { account: owner() })
}

fn core(seat: Seat) -> Core {
    let mut core = Core::new(Settings {
        owner: owner(),
        access: Access::AskSomeone,
    });
    core.accept(Input::SeatChanged(seat));
    core.accept(Input::Connected { link: LINK });
    core
}

fn request(core: &mut Core, program: Program, request: BrokerRequest) -> Vec<Order> {
    core.accept(Input::Requested {
        link: LINK,
        program,
        request,
    })
}

fn attach(core: &mut Core, role: HelperRole) -> Vec<Order> {
    request(core, Program::Forge, BrokerRequest::Attach { role })
}

fn launched(orders: &[Order]) -> Option<HelperId> {
    orders.iter().find_map(|order| match order {
        Order::Launch { helper, .. } => Some(*helper),
        Order::Tell { .. }
        | Order::Update { .. }
        | Order::Stop { .. }
        | Order::SendAttention { .. }
        | Order::Save { .. } => None,
    })
}

fn withdrawn(orders: &[Order]) -> Option<Withdrawal> {
    orders.iter().find_map(|order| match order {
        Order::Tell {
            message: ForgeMessage::Event(BrokerEvent::Withdrawn { reason, .. }),
            ..
        } => Some(*reason),
        Order::Tell { .. }
        | Order::Launch { .. }
        | Order::Update { .. }
        | Order::Stop { .. }
        | Order::SendAttention { .. }
        | Order::Save { .. } => None,
    })
}

fn ready(core: &mut Core, helper: HelperId) -> Vec<Order> {
    core.accept(Input::HelperReady {
        helper,
        endpoint: Endpoint::Pipe("helper".to_owned()),
        ticket: Ticket::issue().expect("randomness"),
    })
}

#[test]
fn a_viewer_follows_sign_out_sign_in_and_lock_with_one_helper_per_session() {
    let mut core = core(active("1"));
    let first = launched(&attach(&mut core, HelperRole::Screen)).expect("a helper starts");
    assert!(matches!(
        ready(&mut core, first).as_slice(),
        [Order::Tell {
            message: ForgeMessage::Event(BrokerEvent::Attached(_)),
            ..
        }]
    ));
    let locked = core.accept(Input::SeatChanged(session(
        "1",
        SessionScene::Locked { account: owner() },
    )));
    assert!(launched(&locked).is_none(), "locking keeps the helper");
    let signed_out = core.accept(Input::SeatChanged(session("0", SessionScene::SignIn)));
    assert!(signed_out.contains(&Order::Stop { helper: first }));
    let second = launched(&signed_out).expect("the sign-in screen gets its own helper");
    assert_eq!(ready(&mut core, first), [Order::Stop { helper: first }]);
    ready(&mut core, second);
    let changing = core.accept(Input::SeatChanged(Seat::Changing));
    assert!(changing.contains(&Order::Stop { helper: second }));
    assert!(launched(&core.accept(Input::SeatChanged(active("2")))).is_some());
}

#[test]
fn another_account_is_never_shown_and_agents_only_get_an_unlocked_desktop() {
    let stranger = session(
        "3",
        SessionScene::Active {
            account: Account::new("guest"),
        },
    );
    let mut core = core(stranger);
    let refused = attach(&mut core, HelperRole::Screen);
    assert!(launched(&refused).is_none());
    assert_eq!(withdrawn(&refused), Some(Withdrawal::AnotherAccount));

    let mut core = self::core(active("1"));
    let helper = launched(&attach(&mut core, HelperRole::Agent)).expect("a helper starts");
    let locked = core.accept(Input::SeatChanged(session(
        "1",
        SessionScene::Locked { account: owner() },
    )));
    assert!(locked.contains(&Order::Stop { helper }));
    assert_eq!(withdrawn(&locked), Some(Withdrawal::NoDesktopForAgents));
}

#[test]
fn agents_share_one_helper_and_a_new_one_waits_until_the_old_one_has_ended() {
    let mut core = core(active("1"));
    let orders = attach(&mut core, HelperRole::Agent);
    let first = launched(&orders).expect("a helper starts");
    let other = LinkId::new(8);
    core.accept(Input::Connected { link: other });
    let again = Input::Requested {
        link: other,
        program: Program::Forge,
        request: BrokerRequest::Attach {
            role: HelperRole::Agent,
        },
    };
    assert_eq!(
        core.accept(again),
        [Order::Tell {
            link: other,
            message: ForgeMessage::Reply(BrokerReply::Refused(BrokerRefusal::AgentsAttached)),
        }]
    );
    let screen = attach(&mut core, HelperRole::Screen);
    assert!(launched(&screen).is_some(), "viewers have their own helper");

    core.accept(Input::Disconnected { link: LINK });
    core.accept(Input::Connected { link: LINK });
    let waiting = attach(&mut core, HelperRole::Agent);
    assert!(
        launched(&waiting).is_none(),
        "the old helper is still ending"
    );
    core.accept(Input::SeatChanged(active("2")));
    let started = core.accept(Input::HelperGone { helper: first });
    assert!(matches!(
        started.as_slice(),
        [Order::Launch { helper, session, .. }]
            if *helper != first && session.id == SessionId::new("2")
    ));
}

#[test]
fn a_crashing_helper_is_restarted_a_few_times_and_then_reported() {
    let mut core = core(active("1"));
    let mut helper = launched(&attach(&mut core, HelperRole::Screen)).expect("a helper starts");
    for _ in 0..2 {
        ready(&mut core, helper);
        helper = launched(&core.accept(Input::HelperGone { helper })).expect("it restarts");
    }
    let given_up = core.accept(Input::HelperGone { helper });
    assert!(launched(&given_up).is_none());
    assert_eq!(withdrawn(&given_up), Some(Withdrawal::HelperFailed));
}

#[test]
fn a_helper_that_ends_at_every_lock_screen_is_always_replaced() {
    let mut core = core(active("1"));
    let mut helper = launched(&attach(&mut core, HelperRole::Screen)).expect("a helper starts");
    for _ in 0..5 {
        ready(&mut core, helper);
        core.accept(Input::SeatChanged(session(
            "1",
            SessionScene::Locked { account: owner() },
        )));
        helper = launched(&core.accept(Input::HelperGone { helper })).expect("it is replaced");
        ready(&mut core, helper);
        core.accept(Input::SeatChanged(active("1")));
    }
}

#[test]
fn forge_can_only_tighten_access_while_an_administrator_can_allow_unattended_use() {
    let mut core = core(active("1"));
    let loosen = BrokerRequest::SetAccess(Access::Unattended);
    assert_eq!(
        request(&mut core, Program::Forge, loosen),
        [Order::Tell {
            link: LINK,
            message: ForgeMessage::Reply(BrokerReply::Refused(BrokerRefusal::NeedsAdministrator)),
        }]
    );
    assert!(
        request(&mut core, Program::Administrator, loosen).contains(&Order::Save {
            link: LINK,
            settings: Settings {
                owner: owner(),
                access: Access::Unattended,
            },
        })
    );
    let tighten = BrokerRequest::SetAccess(Access::AskSomeone);
    assert!(
        request(&mut core, Program::Forge, tighten)
            .iter()
            .any(|order| matches!(order, Order::Save { .. }))
    );
}

#[test]
fn a_connection_cannot_use_another_connections_lease_and_leaves_nothing_running() {
    let mut core = core(active("1"));
    let orders = attach(&mut core, HelperRole::Screen);
    let helper = launched(&orders).expect("a helper starts");
    let lease = orders
        .iter()
        .find_map(|order| match order {
            Order::Tell {
                message: ForgeMessage::Reply(BrokerReply::Leased(lease)),
                ..
            } => Some(*lease),
            Order::Tell { .. }
            | Order::Launch { .. }
            | Order::Update { .. }
            | Order::Stop { .. }
            | Order::SendAttention { .. }
            | Order::Save { .. } => None,
        })
        .expect("a lease");
    let other = LinkId::new(8);
    core.accept(Input::Connected { link: other });
    for request in [
        BrokerRequest::Detach { lease },
        BrokerRequest::SecureAttention { lease },
    ] {
        assert_eq!(
            core.accept(Input::Requested {
                link: other,
                program: Program::Forge,
                request,
            }),
            [Order::Tell {
                link: other,
                message: ForgeMessage::Reply(BrokerReply::Refused(BrokerRefusal::UnknownLease)),
            }]
        );
    }
    assert_eq!(
        core.accept(Input::Disconnected { link: LINK }),
        [Order::Stop { helper }]
    );
}
