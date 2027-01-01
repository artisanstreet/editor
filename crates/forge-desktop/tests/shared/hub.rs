use super::{Hub, Viewer};
use crate::shared::{
    Action, Admission, Backend, Clip, ClipboardItem, Computer, Done, Effect, Facts, Ground, Manner,
    Session, TaskFailure, View, Viewed,
};
use artisan_api::{
    DeviceId, ThreadId,
    desktop::{
        Quality,
        shared::{
            Access, CaptureFailure, ClipboardFailure, Codecs, Command, Control, ControlFailure,
            Cursor, Display, DisplayId, Displays, EntryFailure, Envelope, Event, Extent, Holder,
            Host, HostPlatform, InputFailure, KeyChange, Modifiers, Notice, PROTOCOL,
            ParticipantId, PhysicalKey, Position, Refusal, Reply, Request, Rotation, Scale, Scene,
            SessionToken, Setup, Stage, Update, Version, Watch,
        },
    },
};
use desktop_service::ipc::Account;
use std::{
    future::ready,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, watch},
    time::{advance, sleep},
};

#[derive(Default)]
struct Seen {
    actions: Vec<Action>,
    forgotten: Vec<ParticipantId>,
    shown: Vec<Watch>,
}

struct Machine {
    facts: watch::Sender<Facts>,
    seen: Arc<Mutex<Seen>>,
    stall: Arc<Notify>,
    stalled: bool,
    admission: Option<Admission>,
}

impl Backend for Machine {
    fn facts(&self) -> watch::Receiver<Facts> {
        self.facts.subscribe()
    }

    fn act(&self, actions: Vec<Action>) -> impl Future<Output = Result<(), InputFailure>> {
        self.seen.lock().expect("test lock").actions.extend(actions);
        ready(Ok(()))
    }

    fn secure_attention(&self) -> impl Future<Output = Result<(), InputFailure>> {
        ready(Ok(()))
    }

    fn clip(
        &self,
        _clip: Clip,
    ) -> impl Future<Output = Result<Option<ClipboardItem>, ClipboardFailure>> {
        ready(Err(ClipboardFailure::Unavailable))
    }

    async fn view(&self, view: Envelope<View>) -> Result<Envelope<Viewed>, CaptureFailure> {
        self.seen
            .lock()
            .expect("test lock")
            .shown
            .push(view.message.watch);
        if self.stalled {
            self.stall.notified().await;
        }
        Ok(Envelope::new(Viewed::default()))
    }

    async fn ask(&self, _name: String) -> Result<Admission, EntryFailure> {
        match self.admission {
            Some(admission) => Ok(admission),
            None => std::future::pending().await,
        }
    }

    fn forget(&self, viewer: ParticipantId) -> impl Future<Output = ()> {
        self.seen.lock().expect("test lock").forgotten.push(viewer);
        ready(())
    }
}

struct Setting {
    hub: Arc<Hub<Machine>>,
    facts: watch::Sender<Facts>,
    seen: Arc<Mutex<Seen>>,
}

fn display() -> DisplayId {
    DisplayId::stable("one")
}

fn start(access: Access, admission: Option<Admission>, stalled: bool) -> Setting {
    let displays = Displays::new(
        display(),
        vec![Display {
            id: display(),
            name: "One".to_owned(),
            position: Position { x: 0, y: 0 },
            pixels: Extent {
                width: 10,
                height: 10,
            },
            scale: Scale::try_from(100).expect("a valid scale"),
            rotation: Rotation::Upright,
        }],
    )
    .expect("one display");
    let (facts, _) = watch::channel(Facts {
        host: Host {
            platform: HostPlatform::Windows,
            setup: Setup::Ready { access },
            upkeep: artisan_api::desktop::shared::Upkeep::Current,
            capabilities: Vec::new(),
        },
        session: Session::Account(Account::new("sander")),
        stage: Stage::Showing {
            scene: Scene::Desktop,
            control: Control::Possible,
        },
        displays: Some(displays),
        cursor: Cursor::Hidden,
        touched: None,
        stops: 0,
    });
    let seen = Arc::new(Mutex::new(Seen::default()));
    let hub = Hub::start(Machine {
        facts: facts.clone(),
        seen: Arc::clone(&seen),
        stall: Arc::default(),
        stalled,
        admission,
    });
    Setting { hub, facts, seen }
}

fn version() -> Version {
    PROTOCOL.agree(PROTOCOL).expect("one version")
}

async fn ask(hub: &Arc<Hub<Machine>>, device: &DeviceId, request: Request) -> Reply {
    let wire = Envelope::new(request).encode().expect("encodes");
    let viewer = Viewer {
        device: device.clone(),
    };
    let reply = hub.serve(viewer, wire).await.expect("answers");
    Envelope::<Reply>::decode(&reply).expect("decodes").message
}

async fn open(hub: &Arc<Hub<Machine>>, device: &DeviceId) -> SessionToken {
    let request = Request::Open {
        version: version(),
        name: "Laptop".to_owned(),
    };
    let reply = ask(hub, device, request).await;
    let Reply::Opened { session } = reply else {
        panic!("expected a session, got {reply:?}");
    };
    session
}

fn press() -> Vec<Event> {
    vec![Event::Key {
        key: PhysicalKey::try_from(4).expect("the A key"),
        change: KeyChange::Down,
        modifiers: Modifiers::NONE,
    }]
}

fn hold() -> Command {
    Command::Input(press())
}

fn exchange(session: &SessionToken, sequence: u64, commands: Vec<Command>) -> Request {
    Request::Exchange {
        session: session.clone(),
        sequence,
        commands,
        watch: Watch::Display {
            display: display(),
            quality: Quality::Clarity,
            mbps: None,
            codecs: Codecs::default(),
            shown: Some(artisan_api::desktop::shared::PictureId::new(1)),
        },
    }
}

fn update(reply: Reply) -> Update {
    let Reply::Update(update) = reply else {
        panic!("expected an update, got {reply:?}");
    };
    *update
}

fn released(setting: &Setting) -> usize {
    setting
        .seen
        .lock()
        .expect("test lock")
        .actions
        .iter()
        .filter(|action| {
            matches!(
                action,
                Action::Key {
                    change: KeyChange::Up,
                    ..
                }
            )
        })
        .count()
}

#[tokio::test(start_paused = true)]
async fn a_dropped_request_lets_go_of_held_keys() {
    let setting = start(Access::Unattended, None, true);
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    let wire = Envelope::new(exchange(&session, 0, vec![hold()]))
        .encode()
        .expect("encodes");
    let waiting = setting.hub.serve(
        Viewer {
            device: device.clone(),
        },
        wire,
    );
    tokio::time::timeout(Duration::from_millis(100), waiting)
        .await
        .expect_err("the picture never arrives");
    sleep(Duration::from_millis(1)).await;
    assert_eq!(released(&setting), 1);
}

#[tokio::test(start_paused = true)]
async fn a_repeated_request_resends_the_picture_without_repeating_its_input() {
    let setting = start(Access::Unattended, None, false);
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    for _ in 0..2 {
        update(ask(&setting.hub, &device, exchange(&session, 0, vec![hold()])).await);
    }
    let (typed, shown) = {
        let mut seen = setting.seen.lock().expect("test lock");
        (seen.actions.len(), std::mem::take(&mut seen.shown))
    };
    assert_eq!(typed, 1);
    assert!(matches!(
        shown.as_slice(),
        [
            Watch::Display { shown: Some(_), .. },
            Watch::Display { shown: None, .. }
        ]
    ));
    let late = ask(&setting.hub, &device, exchange(&session, 5, Vec::new())).await;
    assert_eq!(late, Reply::Refused(Refusal::Expired));
}

#[tokio::test(start_paused = true)]
async fn input_that_overtakes_earlier_input_waits_for_it() {
    let setting = start(Access::Unattended, None, false);
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    let letter = |usage| {
        Command::Input(vec![Event::Key {
            key: PhysicalKey::try_from(usage).expect("a letter key"),
            change: KeyChange::Down,
            modifiers: Modifiers::NONE,
        }])
    };
    let (later, earlier) = tokio::join!(
        ask(
            &setting.hub,
            &device,
            exchange(&session, 1, vec![letter(5)])
        ),
        async {
            sleep(Duration::from_millis(30)).await;
            ask(
                &setting.hub,
                &device,
                exchange(&session, 0, vec![letter(4)]),
            )
            .await
        },
    );
    update(later);
    update(earlier);
    let typed: Vec<_> = setting
        .seen
        .lock()
        .expect("test lock")
        .actions
        .iter()
        .filter(|action| {
            matches!(
                action,
                Action::Key {
                    change: KeyChange::Down,
                    ..
                }
            )
        })
        .cloned()
        .collect();
    assert_eq!(
        typed,
        [4, 5].map(|usage| Action::Key {
            key: PhysicalKey::try_from(usage).expect("a letter key"),
            change: KeyChange::Down,
        })
    );
}

#[tokio::test(start_paused = true)]
async fn another_device_cannot_use_a_viewers_session() {
    let setting = start(Access::Unattended, None, false);
    let owner = DeviceId::new();
    let session = open(&setting.hub, &owner).await;
    let other = DeviceId::new();
    let stolen = ask(&setting.hub, &other, exchange(&session, 0, vec![hold()])).await;
    assert_eq!(stolen, Reply::Refused(Refusal::Expired));
    let closed = ask(
        &setting.hub,
        &other,
        Request::Close {
            session: session.clone(),
        },
    )
    .await;
    assert_eq!(closed, Reply::Refused(Refusal::Expired));
    update(ask(&setting.hub, &owner, exchange(&session, 0, Vec::new())).await);
}

#[tokio::test(start_paused = true)]
async fn a_silent_viewer_lets_go_first_and_leaves_later() {
    let setting = start(Access::Unattended, None, false);
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    update(ask(&setting.hub, &device, exchange(&session, 0, vec![hold()])).await);
    sleep(Duration::from_secs(3)).await;
    assert_eq!(released(&setting), 1);
    let still = update(ask(&setting.hub, &device, exchange(&session, 1, Vec::new())).await);
    assert!(matches!(still.roster.holder, Holder::Participant(_)));
    sleep(Duration::from_secs(16)).await;
    assert_eq!(setting.seen.lock().expect("test lock").forgotten.len(), 1);
    let gone = ask(&setting.hub, &device, exchange(&session, 2, Vec::new())).await;
    assert_eq!(gone, Reply::Refused(Refusal::Expired));
}

#[tokio::test(start_paused = true)]
async fn an_agent_and_a_person_watch_together_and_the_person_wins() {
    let setting = start(Access::Unattended, None, false);
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    let agent = setting
        .hub
        .admit_agent("Agent".to_owned(), ThreadId::new())
        .await;
    let turn = agent.turn().await;
    turn.take_control().await.expect("nobody is in control");
    turn.input(press()).await.expect("the agent is in control");
    let watching = update(ask(&setting.hub, &device, exchange(&session, 0, Vec::new())).await);
    assert_eq!(watching.roster.participants.len(), 2);
    let typing = update(ask(&setting.hub, &device, exchange(&session, 1, vec![hold()])).await);
    assert_eq!(typing.roster.holder, Holder::Participant(typing.roster.you));
    assert!(typing.notices.is_empty());
    assert_eq!(released(&setting), 1);
    assert_eq!(turn.input(press()).await, Err(InputFailure::NotHolding));
}

#[tokio::test(start_paused = true)]
async fn approval_by_someone_ends_when_they_sign_out_but_unattended_access_continues() {
    let asked = start(Access::AskSomeone, Some(Admission::Approved), false);
    let unattended = start(Access::Unattended, None, false);
    let device = DeviceId::new();
    for (setting, survives) in [(&asked, false), (&unattended, true)] {
        let session = open(&setting.hub, &device).await;
        sleep(Duration::from_millis(1)).await;
        update(ask(&setting.hub, &device, exchange(&session, 0, vec![hold()])).await);
        setting.facts.send_modify(|facts| {
            facts.session = Session::SignIn;
            facts.stage = Stage::Showing {
                scene: Scene::SignIn,
                control: Control::Possible,
            };
        });
        sleep(Duration::from_millis(300)).await;
        assert_eq!(released(setting), 1);
        let reply = ask(&setting.hub, &device, exchange(&session, 1, vec![hold()])).await;
        if survives {
            assert!(update(reply).notices.is_empty());
        } else {
            assert_eq!(reply, Reply::Refused(Refusal::ApproverLeft));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn waiting_for_approval_does_not_hold_up_others_and_runs_out() {
    let setting = start(Access::AskSomeone, None, false);
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    let first = ask(&setting.hub, &device, exchange(&session, 0, vec![hold()])).await;
    assert!(matches!(first, Reply::AwaitingApproval { sequence: 0, .. }));
    let mut sequence = 1;
    let refused = loop {
        let request = exchange(&session, sequence, Vec::new());
        let reply = ask(&setting.hub, &device, request).await;
        if !matches!(reply, Reply::AwaitingApproval { .. }) {
            break reply;
        }
        sequence += 1;
        advance(Duration::from_secs(5)).await;
    };
    assert_eq!(
        refused,
        Reply::Refused(Refusal::Entry(EntryFailure::ApprovalExpired))
    );
    assert!(setting.seen.lock().expect("test lock").actions.is_empty());
}

#[tokio::test(start_paused = true)]
async fn stopping_at_the_computer_ends_every_viewer() {
    let setting = start(Access::Unattended, None, false);
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    update(ask(&setting.hub, &device, exchange(&session, 0, vec![hold()])).await);
    setting.facts.send_modify(|facts| facts.stops = 1);
    sleep(Duration::from_millis(300)).await;
    assert_eq!(released(&setting), 1);
    let ended = ask(&setting.hub, &device, exchange(&session, 1, Vec::new())).await;
    assert_eq!(ended, Reply::Refused(Refusal::Stopped));
}

#[tokio::test(start_paused = true)]
async fn input_during_a_blocked_screen_says_why() {
    let setting = start(Access::Unattended, None, false);
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    let obstacle = artisan_api::desktop::shared::Obstacle::SystemForbids;
    setting.facts.send_modify(|facts| {
        facts.stage = Stage::Showing {
            scene: Scene::SignIn,
            control: Control::Blocked(obstacle),
        };
    });
    let blocked = update(ask(&setting.hub, &device, exchange(&session, 0, vec![hold()])).await);
    assert_eq!(
        blocked.notices,
        [Notice::Input(InputFailure::Blocked(obstacle))]
    );
}

#[derive(Default)]
struct Browser {
    running: Mutex<Vec<Ground>>,
    slow: bool,
}

struct Scroll;

impl Computer for Browser {
    type Task = Scroll;
    type Outcome = ();

    async fn perform(&self, _task: &Scroll, ground: Ground) -> Result<(Effect, ()), TaskFailure> {
        self.running.lock().expect("test lock").push(ground);
        if ground == Ground::Background {
            return Err(TaskFailure::NeedsForeground);
        }
        if self.slow {
            sleep(Duration::from_secs(60)).await;
        }
        Ok((Effect::Confirmed, ()))
    }
}

#[tokio::test(start_paused = true)]
async fn an_action_that_needs_the_foreground_only_gets_it_when_allowed_and_free() {
    let setting = start(Access::Unattended, None, false);
    let browser = Browser::default();
    let agent = setting
        .hub
        .admit_agent("Agent".to_owned(), ThreadId::new())
        .await;
    let turn = agent.turn().await;
    assert_eq!(
        turn.perform(&browser, &Scroll, Manner::BackgroundOnly)
            .await,
        Err(TaskFailure::NeedsForeground)
    );
    assert_eq!(
        turn.perform(&browser, &Scroll, Manner::ForegroundIfNeeded)
            .await,
        Ok(Done {
            ground: Ground::Foreground,
            effect: Effect::Confirmed,
            outcome: (),
        })
    );
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    update(ask(&setting.hub, &device, exchange(&session, 0, vec![hold()])).await);
    browser.running.lock().expect("test lock").clear();
    let refused = async {
        turn.perform(&browser, &Scroll, Manner::ForegroundIfNeeded)
            .await
    };
    let typing = async {
        for sequence in 1..100 {
            sleep(Duration::from_secs(1)).await;
            update(
                ask(
                    &setting.hub,
                    &device,
                    exchange(&session, sequence, vec![hold()]),
                )
                .await,
            );
        }
    };
    let result = tokio::select! {
        result = refused => result,
        () = typing => unreachable!("typing never ends"),
    };
    assert_eq!(
        result,
        Err(TaskFailure::Foreground(ControlFailure::PersonActive))
    );
    assert_eq!(
        *browser.running.lock().expect("test lock"),
        [Ground::Background]
    );
}

#[tokio::test(start_paused = true)]
async fn a_person_interrupts_a_foreground_action() {
    let setting = start(Access::Unattended, None, false);
    let browser = Browser {
        slow: true,
        ..Browser::default()
    };
    let agent = setting
        .hub
        .admit_agent("Agent".to_owned(), ThreadId::new())
        .await;
    let turn = agent.turn().await;
    let device = DeviceId::new();
    let session = open(&setting.hub, &device).await;
    let began = tokio::time::Instant::now();
    let (result, _) = tokio::join!(
        turn.perform(&browser, &Scroll, Manner::ForegroundIfNeeded),
        async {
            sleep(Duration::from_secs(1)).await;
            ask(&setting.hub, &device, exchange(&session, 0, vec![hold()])).await
        }
    );
    assert_eq!(result, Err(TaskFailure::Interrupted));
    assert!(began.elapsed() < Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn a_touch_from_before_an_agent_took_over_does_not_make_it_let_go() {
    let setting = start(Access::Unattended, None, false);
    let agent = setting
        .hub
        .admit_agent("Agent".to_owned(), ThreadId::new())
        .await;
    let touch = || {
        setting
            .facts
            .send_modify(|facts| facts.touched = Some(tokio::time::Instant::now()));
    };
    touch();
    sleep(Duration::from_secs(10)).await;
    let turn = agent.turn().await;
    turn.take_control().await.expect("the person is idle");
    turn.input(press()).await.expect("the agent is in control");
    sleep(Duration::from_secs(2)).await;
    assert_eq!(released(&setting), 0);
    touch();
    sleep(Duration::from_secs(1)).await;
    assert_eq!(released(&setting), 1);
}

#[tokio::test(start_paused = true)]
async fn agents_on_one_desktop_take_turns() {
    let setting = start(Access::Unattended, None, false);
    let browser = Browser::default();
    let first = setting
        .hub
        .admit_agent("First".to_owned(), ThreadId::new())
        .await;
    let second = setting
        .hub
        .admit_agent("Second".to_owned(), ThreadId::new())
        .await;
    let turn = first.turn().await;
    turn.perform(&browser, &Scroll, Manner::ForegroundIfNeeded)
        .await
        .expect("nobody is in control");
    tokio::time::timeout(Duration::from_secs(30), second.turn())
        .await
        .expect_err("the first agent is not finished");
    drop(turn);
    let done = second
        .turn()
        .await
        .perform(&browser, &Scroll, Manner::ForegroundIfNeeded)
        .await
        .expect("the first agent let go of the desktop");
    assert_eq!(done.ground, Ground::Foreground);
}
