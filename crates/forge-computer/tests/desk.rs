use super::{Desk, DeskFailure, Origin, Reply, Run as _};
use crate::{
    attach::{AttachError, Source},
    command::{Call, Command, Request},
    driver::Driver,
    task::System,
};
use artisan_api::{
    ThreadId,
    desktop::shared::{
        Access, ButtonChange, CaptureFailure, ClipboardFailure, Control, Cursor, Display,
        DisplayId, Displays, EntryFailure, Envelope, Extent, Host, HostPlatform, InputFailure,
        ParticipantId, Position, Rotation, Scale, Scene, Setup, Stage, Upkeep,
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use desktop_service::ipc::Account;
use forge_desktop::shared::{
    Action, Admission, Backend, Clip, ClipboardItem, Facts, Hub, Session, View, Viewed,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    future::ready,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream},
    sync::{Notify, watch},
    time::Instant,
};

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one way a pretend app misbehaves"
)]
struct App {
    asked: Vec<(String, Value)>,
    withdrawn: usize,
    field: String,
    loses_text: bool,
    foreground_only: HashSet<&'static str>,
    hangs_on: Option<&'static str>,
    revision: u64,
    moves_once: bool,
    colour: Option<&'static str>,
    list: Option<List>,
    stamped: usize,
    leaves_menus_open: bool,
    prompting: bool,
    unsettable: bool,
    reads_in: u64,
    fleeting: bool,
    ignores_presses: bool,
    clips_values: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Colours,
    Tools,
}

#[derive(Clone)]
struct Helper {
    system: System,
    app: Arc<Mutex<App>>,
    hung: Arc<Notify>,
    withdrew: Arc<Notify>,
}

fn failed(code: &str, text: &str) -> Value {
    json!({"failed":{"code":code,"text":text,"data":null}})
}

fn done(data: &Value) -> Value {
    json!({"done":{"data":data,"picture":null}})
}

fn blank() -> String {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(400, 300)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("a picture");
    STANDARD.encode(bytes.into_inner())
}

impl App {
    fn window(&self) -> Value {
        let element = |index: u64, role: &str, label: &str, value: Option<&str>| {
            json!({
                "element_index":index,"role":role,"label":label,"value":value,
                "element_token":format!("{}:{index}", self.revision),
                "parent_index": (index > 0).then_some(0)
            })
        };
        let mut elements = vec![
            element(0, "window", "Notes", None),
            element(1, "button", "Save", None),
            element(2, "text field", "Title", Some(&self.field)),
            element(3, "button", "Share", None),
        ];
        if let Some(colour) = self.colour {
            elements.push(element(4, "combo box", "Colour", Some(colour)));
            elements.push(element(5, "menu item", "Tools", None));
        }
        match self.list {
            Some(List::Colours) => {
                elements.push(element(6, "list item", "Red", None));
                elements.push(element(7, "list item", "Green", None));
            }
            Some(List::Tools) => elements.push(element(8, "menu item", "Stamp…\tCtrl+T", None)),
            None => {}
        }
        json!({"elements":elements})
    }

    fn answer(&mut self, tool: &str, arguments: &Value) -> Value {
        if let Some(token) = arguments.get("element_token").and_then(Value::as_str) {
            if std::mem::take(&mut self.moves_once) {
                self.revision += 1;
            }
            if !token.starts_with(&format!("{}:", self.revision)) {
                return failed("stale_element_token", "stale");
            }
        }
        if self.foreground_only.contains(tool) && arguments["delivery_mode"] == "background" {
            return failed("background_unavailable", "needs the foreground");
        }
        match tool {
            "list_windows" if self.prompting => done(&json!({"windows":[
                {"window_id":1,"pid":7,"app_name":"Notes","title":"Draft","z_index":3},
                {"window_id":9,"pid":5,"app_name":"Sign in","title":"Sign in","z_index":9,
                 "program":"polkit-kde-authentication-agent-1"}
            ]})),
            "list_windows" => done(&json!({"windows":[
                {"window_id":1,"pid":7,"app_name":"Notes","title":"Draft","z_index":3,
                 "bounds":{"x":100,"y":50,"width":400,"height":300}},
                {"window_id":2,"pid":8,"app_name":"KeePassXC","title":"Vault","z_index":2},
                {"window_id":3,"pid":9,"app_name":"Artisan Editor","title":"Artisan","z_index":1}
            ]})),
            "get_window_state" => {
                let mut window = self.window();
                if arguments["timeout_ms"].as_u64() < Some(self.reads_in) {
                    window["elements"]
                        .as_array_mut()
                        .expect("elements")
                        .truncate(1);
                    window["truncation_reason"] = json!("timeout");
                }
                if arguments["include_screenshot"] == true {
                    for element in window["elements"].as_array_mut().expect("elements") {
                        element["screenshot_frame"] = json!({"x":10,"y":20,"w":4,"h":6});
                    }
                    return json!({"done":{"data":window,"picture":blank()}});
                }
                done(&window)
            }
            "type_text" => {
                let text = arguments["text"].as_str().expect("text");
                if self.loses_text {
                    self.field.extend(text.chars().take(3));
                    return failed("type_text_incomplete", "part");
                }
                self.field.push_str(text);
                done(&json!({"effect":"sent"}))
            }
            "click" if self.colour.is_some() => {
                let pressed = match arguments["element_token"].as_str() {
                    Some(token) if self.fleeting && token.ends_with(":7") => {
                        return failed("stale_element_token", "stale");
                    }
                    Some(token) if self.ignores_presses && token.ends_with(":7") => {
                        return done(&json!({"effect":"unverifiable"}));
                    }
                    Some(token) => token.split_once(':').expect("an index").1,
                    None => "7",
                };
                self.list = match pressed {
                    "4" => Some(List::Colours),
                    "5" if self.list.is_none() => Some(List::Tools),
                    "7" => {
                        self.colour = Some("Green");
                        None
                    }
                    "8" => {
                        self.stamped += 1;
                        None
                    }
                    _ => None,
                };
                done(&json!({"effect":"unverifiable"}))
            }
            "set_value" if self.unsettable => failed("set_value_unavailable", "no way to write"),
            "set_value" if self.clips_values => {
                let mut value = arguments["value"].as_str().expect("a value").to_owned();
                value.pop();
                self.field = value;
                done(&json!({"effect":"unverifiable"}))
            }
            "bring_to_front" => done(&json!({"previous_fg_hwnd":"0x2"})),
            "set_value" if self.colour.is_some() => done(&json!({"effect":"unverifiable"})),
            "invoke_menu" if self.colour.is_some() => {
                if self.leaves_menus_open {
                    self.list = Some(List::Tools);
                }
                failed("menu_path_unavailable", "menu path segment 0 was not found")
            }
            "press_key" if arguments["key"] == "escape" => {
                self.list = None;
                done(&json!({"effect":"unverifiable"}))
            }
            "press_key" => failed("other", "no such key"),
            _ => done(&json!({"effect":"confirmed"})),
        }
    }
}

impl Helper {
    fn app(&self) -> MutexGuard<'_, App> {
        self.app.lock().expect("test lock")
    }

    fn sent(&self, tool: &str) -> Vec<Value> {
        self.app()
            .asked
            .iter()
            .filter(|(asked, _)| asked == tool)
            .map(|(_, arguments)| arguments.clone())
            .collect()
    }

    async fn serve(self, stream: DuplexStream) {
        let (input, mut output) = tokio::io::split(stream);
        output.write_all(b"\"ready\"\n").await.expect("greets");
        let mut lines = BufReader::new(input).lines();
        while let Some(line) = lines.next_line().await.expect("reads") {
            let order: Value = serde_json::from_str(&line).expect("an order");
            if order.get("withdraw").is_some() {
                self.app().withdrawn += 1;
                self.withdrew.notify_one();
            }
            let Some(call) = order.get("call") else {
                continue;
            };
            let tool = call["tool"].as_str().expect("a tool").to_owned();
            let outcome = {
                let mut app = self.app();
                app.asked.push((tool.clone(), call["arguments"].clone()));
                if app.hangs_on.is_some_and(|hangs| hangs == tool) {
                    self.hung.notify_one();
                    continue;
                }
                app.answer(&tool, &call["arguments"])
            };
            let mut report =
                serde_json::to_vec(&json!({"answer":{"id":call["id"],"outcome":outcome}}))
                    .expect("encodes");
            report.push(b'\n');
            output.write_all(&report).await.expect("answers");
        }
    }
}

impl Source for Helper {
    async fn open(&self) -> Result<Driver, AttachError> {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        tokio::spawn(self.clone().serve(theirs));
        Ok(Driver::open_on(self.system, ours, ()).await?)
    }
}

#[derive(Clone, Default)]
struct Person {
    answer: Option<Admission>,
    asked: Arc<Mutex<Vec<String>>>,
}

struct Machine {
    facts: watch::Sender<Facts>,
    acted: Arc<Mutex<Vec<Action>>>,
    person: Person,
    board: Arc<Mutex<Vec<ClipboardItem>>>,
}

impl Backend for Machine {
    fn facts(&self) -> watch::Receiver<Facts> {
        self.facts.subscribe()
    }

    fn act(&self, actions: Vec<Action>) -> impl Future<Output = Result<(), InputFailure>> {
        let foreign = actions
            .iter()
            .any(|action| matches!(action, Action::Text(text) if !text.as_str().is_ascii()));
        if foreign {
            return ready(Err(InputFailure::Untypable));
        }
        self.acted.lock().expect("test lock").extend(actions);
        ready(Ok(()))
    }

    fn secure_attention(&self) -> impl Future<Output = Result<(), InputFailure>> {
        ready(Ok(()))
    }

    fn clip(
        &self,
        clip: Clip,
    ) -> impl Future<Output = Result<Option<ClipboardItem>, ClipboardFailure>> {
        let mut board = self.board.lock().expect("test lock");
        ready(match clip {
            Clip::Read => board
                .last()
                .cloned()
                .map(Some)
                .ok_or(ClipboardFailure::Empty),
            Clip::Write(item) => {
                board.push(item);
                Ok(None)
            }
        })
    }

    fn view(
        &self,
        _view: Envelope<View>,
    ) -> impl Future<Output = Result<Envelope<Viewed>, CaptureFailure>> {
        ready(Ok(Envelope::new(Viewed::default())))
    }

    async fn ask(&self, name: String) -> Result<Admission, EntryFailure> {
        self.person.asked.lock().expect("test lock").push(name);
        match self.person.answer {
            Some(admission) => Ok(admission),
            None => std::future::pending().await,
        }
    }

    fn forget(&self, _viewer: ParticipantId) -> impl Future<Output = ()> {
        ready(())
    }
}

struct Setting {
    desk: Desk<Machine, Helper>,
    facts: watch::Sender<Facts>,
    helper: Helper,
    person: Person,
    acted: Arc<Mutex<Vec<Action>>>,
    board: Arc<Mutex<Vec<ClipboardItem>>>,
}

fn showing(scene: Scene) -> Stage {
    Stage::Showing {
        scene,
        control: Control::Possible,
    }
}

fn start(access: Access, answer: Option<Admission>) -> Setting {
    start_on(System::Windows, access, answer)
}

fn start_on(system: System, access: Access, answer: Option<Admission>) -> Setting {
    let id = DisplayId::stable("one");
    let displays = Displays::new(
        id,
        vec![Display {
            id,
            name: "One".to_owned(),
            position: Position { x: 0, y: 0 },
            pixels: Extent {
                width: 1280,
                height: 800,
            },
            scale: Scale::try_from(100).expect("a valid scale"),
            rotation: Rotation::Upright,
        }],
    )
    .expect("one display");
    let (facts, seen) = watch::channel(Facts {
        host: Host {
            platform: HostPlatform::Windows,
            setup: Setup::Ready { access },
            upkeep: Upkeep::Current,
            capabilities: Vec::new(),
        },
        session: Session::Account(Account::new("ada")),
        stage: showing(Scene::Desktop),
        displays: Some(displays),
        cursor: Cursor::Hidden,
        touched: None,
        stops: 0,
    });
    let person = Person {
        answer,
        asked: Arc::default(),
    };
    let helper = Helper {
        system,
        app: Arc::default(),
        hung: Arc::default(),
        withdrew: Arc::default(),
    };
    let acted: Arc<Mutex<Vec<Action>>> = Arc::default();
    let board: Arc<Mutex<Vec<ClipboardItem>>> = Arc::default();
    let hub = Hub::start(Machine {
        facts: facts.clone(),
        acted: Arc::clone(&acted),
        person: person.clone(),
        board: Arc::clone(&board),
    });
    Setting {
        desk: Desk::new(hub, seen, helper.clone()),
        facts,
        helper,
        person,
        acted,
        board,
    }
}

fn command(tool: &str, arguments: Value) -> Command {
    match Call::parse(tool, arguments).expect("a call").request {
        Request::Run(command) => command,
        Request::Handoff { message } => panic!("expected a command, got a handoff: {message}"),
    }
}

impl Setting {
    async fn ask(
        &self,
        origin: Origin,
        thread: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<String, DeskFailure> {
        let thread = ThreadId(thread.to_owned());
        match self
            .desk
            .run(origin, &thread, "Agent", &command(tool, arguments))
            .await?
        {
            Reply::Seen { text, .. } => Ok(text),
            Reply::Named { app } => Ok(app),
        }
    }

    async fn here(&self, tool: &str, arguments: Value) -> Result<String, DeskFailure> {
        self.ask(Origin::Here, "t1", tool, arguments).await
    }

    async fn elsewhere(&self, thread: &str) -> Result<String, DeskFailure> {
        self.ask(Origin::Elsewhere, thread, "windows", json!({}))
            .await
    }

    async fn looked(&self) -> Refs {
        self.here("windows", json!({})).await.expect("lists");
        let text = self
            .here("look", json!({"window":"w1","screenshot":false}))
            .await
            .expect("looks");
        let of = |name: &str| {
            let line = text
                .lines()
                .find(|line| line.contains(&format!("{name:?}")) && line.contains("[e"))
                .expect("the element");
            let (_, after) = line.split_once('[').expect("a ref");
            after.split_once(']').expect("a ref").0.to_owned()
        };
        Refs {
            save: of("Save"),
            title: of("Title"),
            share: of("Share"),
        }
    }

    async fn looked_at_colours(&self) -> String {
        self.helper.app().colour = Some("Red");
        self.here("windows", json!({})).await.expect("lists");
        let text = self
            .here("look", json!({"window":"w1","screenshot":false}))
            .await
            .expect("looks");
        let (_, after) = text.split_once("\"Colour\" [").expect("the combo box");
        after.split_once(']').expect("a ref").0.to_owned()
    }

    async fn act(&self, steps: Value) -> String {
        self.here(
            "act",
            json!({"window":"w1","steps":steps,"screenshot":false}),
        )
        .await
        .expect("acts")
    }

    fn by_hand(&self) -> Vec<String> {
        self.acted
            .lock()
            .expect("test lock")
            .iter()
            .filter_map(|action| {
                if let Action::Button {
                    at,
                    change: ButtonChange::Down { .. },
                    ..
                } = action
                {
                    Some(format!("press {},{}", at.x, at.y))
                } else if let Action::Text(text) = action {
                    Some(format!("type {}", text.as_str()))
                } else {
                    None
                }
            })
            .collect()
    }

    fn asked_people(&self) -> usize {
        self.person.asked.lock().expect("test lock").len()
    }
}

struct Refs {
    save: String,
    title: String,
    share: String,
}

#[tokio::test(start_paused = true)]
async fn a_batch_stops_at_the_first_failure_and_reports_the_window_after_it() {
    let desk = start(Access::Unattended, None);
    let refs = desk.looked().await;
    let text = desk
        .act(json!([
            {"do":"type","text":"Plan","on":refs.title},
            {"do":"keys","keys":"Enter"},
            {"do":"click","on":refs.save}
        ]))
        .await;
    assert!(text.contains("1. type 4 characters in"), "{text}");
    assert!(
        text.contains("2. press Enter: FAILED: no such key"),
        "{text}"
    );
    assert!(text.contains("1 later step was not run"), "{text}");
    assert!(text.contains("\"Plan\""), "the change is shown: {text}");
    assert!(desk.helper.sent("click").is_empty());
}

#[tokio::test(start_paused = true)]
async fn text_that_arrived_in_part_is_read_back_and_never_sent_again() {
    let desk = start(Access::Unattended, None);
    let refs = desk.looked().await;
    desk.helper.app().loses_text = true;
    let text = desk
        .act(json!([
            {"do":"type","text":"Plan B","on":refs.title},
            {"do":"click","on":refs.save}
        ]))
        .await;
    assert!(
        text.contains("only part of the text arrived; the field reads \"Pla\""),
        "{text}"
    );
    assert_eq!(desk.helper.sent("type_text").len(), 1);
    assert!(desk.helper.sent("click").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_moved_element_is_found_again_before_it_is_clicked() {
    let desk = start(Access::Unattended, None);
    let refs = desk.looked().await;
    desk.helper.app().moves_once = true;
    let text = desk.act(json!([{"do":"click","on":refs.share}])).await;
    assert!(text.contains("done in the background, confirmed"), "{text}");
    let tokens: Vec<Value> = desk
        .helper
        .sent("click")
        .iter()
        .map(|click| click["element_token"].clone())
        .collect();
    assert_eq!(tokens, [json!("0:3"), json!("1:3")]);
}

#[tokio::test(start_paused = true)]
async fn the_foreground_is_used_only_when_no_person_is_using_the_computer() {
    let desk = start(Access::Unattended, None);
    let refs = desk.looked().await;
    desk.helper.app().foreground_only.insert("click");
    let step = json!([{"do":"click","on":refs.save}]);
    let free = desk.act(step.clone()).await;
    assert!(free.contains("done in the foreground"), "{free}");
    let touching = tokio::spawn({
        let facts = desk.facts.clone();
        async move {
            loop {
                facts.send_modify(|facts| facts.touched = Some(Instant::now()));
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    });
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let before = desk.helper.sent("click").len();
    let busy = desk.act(step).await;
    touching.abort();
    assert!(
        busy.contains("The user is using the mouse or keyboard"),
        "{busy}"
    );
    let sent = desk.helper.sent("click");
    assert_eq!(sent.len(), before + 1);
    assert_eq!(sent[before]["delivery_mode"], "background");
}

#[tokio::test(start_paused = true)]
async fn typing_follows_a_click_that_had_to_take_the_focus() {
    let desk = start(Access::Unattended, None);
    let refs = desk.looked().await;
    desk.helper.app().foreground_only.insert("click");
    let text = desk
        .act(json!([
            {"do":"click","on":refs.save},
            {"do":"type","text":"Plan B"}
        ]))
        .await;
    let typed = desk.helper.sent("type_text");
    assert_eq!(typed.len(), 1, "{text}");
    assert_eq!(typed[0]["delivery_mode"], "foreground");
}

#[tokio::test(start_paused = true)]
async fn password_managers_and_artisan_itself_are_refused_before_the_app_is_read() {
    let desk = start(Access::Unattended, None);
    desk.here("windows", json!({})).await.expect("lists");
    for window in ["w2", "w3"] {
        for (tool, arguments) in [
            ("look", json!({"window":window})),
            (
                "act",
                json!({"window":window,"steps":[{"do":"keys","keys":"a"}]}),
            ),
        ] {
            let refused = desk.here(tool, arguments).await.expect_err("refused");
            assert!(matches!(refused, DeskFailure::Refused { .. }), "{refused}");
        }
    }
    desk.here("open", json!({"app":"KeePassXC"}))
        .await
        .expect_err("refused");
    assert!(desk.helper.sent("get_window_state").is_empty());
    assert!(desk.helper.sent("list_apps").is_empty());
}

#[tokio::test(start_paused = true)]
async fn stopping_the_agent_withdraws_the_action_it_was_in() {
    let desk = start(Access::Unattended, None);
    let refs = desk.looked().await;
    desk.helper.app().hangs_on = Some("click");
    {
        let acting = desk.act(json!([{"do":"click","on":refs.save}]));
        tokio::select! {
            text = acting => panic!("the click hangs, but it answered {text}"),
            () = desk.helper.hung.notified() => {}
        }
    }
    desk.helper.withdrew.notified().await;
    assert_eq!(desk.helper.app().withdrawn, 1);
}

#[tokio::test(start_paused = true)]
async fn a_locked_desktop_is_never_reached() {
    let desk = start(Access::Unattended, None);
    desk.facts
        .send_modify(|facts| facts.stage = showing(Scene::Locked));
    assert_eq!(
        desk.here("windows", json!({})).await,
        Err(DeskFailure::NoDesktop {})
    );
    assert!(desk.helper.app().asked.is_empty());
}

#[tokio::test(start_paused = true)]
async fn someone_at_the_computer_is_asked_once_for_each_thread_from_elsewhere() {
    let desk = start(Access::AskSomeone, Some(Admission::Approved));
    desk.here("windows", json!({}))
        .await
        .expect("its own agents aren't asked about");
    assert_eq!(desk.asked_people(), 0);
    desk.elsewhere("a/t1").await.expect("approved");
    desk.elsewhere("a/t1").await.expect("still approved");
    assert_eq!(desk.asked_people(), 1);
    desk.elsewhere("a/t2").await.expect("approved");
    assert_eq!(
        desk.asked_people(),
        2,
        "another thread is asked about again"
    );
    desk.facts
        .send_modify(|facts| facts.session = Session::Account(Account::new("grace")));
    desk.elsewhere("a/t1").await.expect("approved");
    assert_eq!(
        desk.asked_people(),
        3,
        "another person is asked for themselves"
    );
}

#[tokio::test(start_paused = true)]
async fn a_declined_thread_does_nothing_and_does_not_ask_again() {
    let desk = start(Access::AskSomeone, Some(Admission::Declined));
    for _ in 0..2 {
        assert_eq!(desk.elsewhere("a/t1").await, Err(DeskFailure::Declined {}));
    }
    assert_eq!(desk.asked_people(), 1);
    assert!(desk.helper.app().asked.is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_request_expires_and_does_nothing() {
    let desk = start(Access::AskSomeone, None);
    assert_eq!(
        desk.elsewhere("a/t1").await,
        Err(DeskFailure::NobodyAnswered {})
    );
    assert!(desk.helper.app().asked.is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_option_that_cannot_be_set_directly_is_chosen_from_the_open_list() {
    let desk = start(Access::Unattended, None);
    let colour = desk.looked_at_colours().await;
    let text = desk
        .act(json!([{"do":"set","on":colour,"value":"Green"}]))
        .await;
    assert!(text.contains("done in the foreground, confirmed"), "{text}");
    assert_eq!(desk.helper.app().colour, Some("Green"));
}

#[tokio::test(start_paused = true)]
async fn an_option_that_is_new_on_every_read_is_clicked_where_it_stands() {
    let desk = start(Access::Unattended, None);
    desk.helper.app().fleeting = true;
    let colour = desk.looked_at_colours().await;
    desk.act(json!([{"do":"set","on":colour,"value":"Green"}]))
        .await;
    assert_eq!(desk.helper.app().colour, Some("Green"));
}

#[tokio::test(start_paused = true)]
async fn an_option_on_a_mac_that_takes_no_press_is_clicked_where_it_stands() {
    let desk = start_on(System::Macos, Access::Unattended, None);
    desk.helper.app().ignores_presses = true;
    let colour = desk.looked_at_colours().await;
    desk.act(json!([{"do":"set","on":colour,"value":"Green"}]))
        .await;
    assert_eq!(desk.helper.app().colour, Some("Green"));
}

#[tokio::test(start_paused = true)]
async fn an_option_the_list_does_not_hold_leaves_the_field_alone_and_the_list_closed() {
    let desk = start(Access::Unattended, None);
    let colour = desk.looked_at_colours().await;
    let text = desk
        .act(json!([{"do":"set","on":colour,"value":"Pink"}]))
        .await;
    assert!(text.contains("the field reads \"Red\""), "{text}");
    assert!(desk.helper.app().list.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_menu_the_app_hides_from_the_menu_bar_is_opened_and_walked() {
    let desk = start(Access::Unattended, None);
    desk.looked_at_colours().await;
    let text = desk
        .act(json!([{"do":"menu","path":["Tools","Stamp"]}]))
        .await;
    assert!(text.contains("sent in the foreground"), "{text}");
    assert_eq!(desk.helper.app().stamped, 1);
    let text = desk
        .act(json!([{"do":"menu","path":["Tools","Print"]}]))
        .await;
    assert!(
        text.contains("Tools has no Print; it holds Stamp"),
        "{text}"
    );
    assert!(desk.helper.app().list.is_none());
}

#[tokio::test(start_paused = true)]
async fn a_menu_the_first_try_left_open_is_not_closed_by_the_second() {
    let desk = start(Access::Unattended, None);
    desk.looked_at_colours().await;
    desk.helper.app().leaves_menus_open = true;
    desk.act(json!([{"do":"menu","path":["Tools","Stamp"]}]))
        .await;
    assert_eq!(desk.helper.app().stamped, 1);
}

#[tokio::test(start_paused = true)]
async fn scrolling_after_reading_without_a_picture_still_aims_at_the_element() {
    let desk = start(Access::Unattended, None);
    let refs = desk.looked().await;
    desk.act(json!([{"do":"scroll","on":refs.title,"direction":"down"}]))
        .await;
    let sent = desk.helper.sent("scroll");
    assert_eq!((&sent[0]["x"], &sent[0]["y"]), (&json!(12.0), &json!(23.0)));
}

#[tokio::test(start_paused = true)]
async fn linux_sends_what_an_app_only_takes_in_the_foreground_with_the_real_mouse() {
    let desk = start_on(System::Linux, Access::Unattended, None);
    desk.looked().await;
    desk.helper.app().foreground_only.insert("click");
    let text = desk
        .act(json!([{"do":"click","on":{"x":60.0,"y":80.0}}]))
        .await;
    assert_eq!(desk.by_hand(), ["press 130,90"], "{text}");
    let fronts: Vec<Value> = desk
        .helper
        .sent("bring_to_front")
        .iter()
        .map(|front| front["window_id"].clone())
        .collect();
    assert_eq!(fronts, [json!(1), json!(2)]);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_typed_or_clicked_while_a_password_prompt_is_open() {
    let desk = start_on(System::Linux, Access::Unattended, None);
    desk.looked().await;
    desk.helper.app().foreground_only.insert("click");
    desk.helper.app().prompting = true;
    let text = desk
        .act(json!([{"do":"click","on":{"x":60.0,"y":80.0}}]))
        .await;
    assert!(text.contains("always left to the user"), "{text}");
    assert!(desk.by_hand().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_field_that_cannot_be_set_is_selected_and_typed_over() {
    let desk = start_on(System::Linux, Access::Unattended, None);
    let refs = desk.looked().await;
    desk.helper.app().unsettable = true;
    desk.act(json!([{"do":"set","on":refs.title,"value":"New"}]))
        .await;
    assert_eq!(desk.by_hand(), ["press 112,73", "type a", "type New"]);
}

#[tokio::test(start_paused = true)]
async fn a_field_that_lost_the_end_of_its_value_is_selected_and_typed_over() {
    let desk = start_on(System::Linux, Access::Unattended, None);
    let refs = desk.looked().await;
    desk.helper.app().clips_values = true;
    desk.act(json!([{"do":"set","on":refs.title,"value":"New"}]))
        .await;
    assert_eq!(desk.by_hand(), ["press 112,73", "type a", "type New"]);
}

#[tokio::test(start_paused = true)]
async fn letters_the_layout_lacks_are_pasted_and_what_was_copied_is_put_back() {
    let text = |text: &str| ClipboardItem::Text(text.to_owned().try_into().expect("short text"));
    let picture = ClipboardItem::Png(vec![1, 2, 3]);
    for (copied, back) in [
        (Some(text("mine")), text("mine")),
        (Some(picture.clone()), picture),
        (None, text("")),
    ] {
        let desk = start_on(System::Linux, Access::Unattended, None);
        let refs = desk.looked().await;
        desk.helper.app().foreground_only.insert("type_text");
        desk.board.lock().expect("test lock").extend(copied);
        desk.act(json!([{"do":"type","on":refs.title,"text":"日本"}]))
            .await;
        let board = desk.board.lock().expect("test lock").clone();
        assert!(board.ends_with(&[text("日本"), back]), "{board:?}");
        assert_eq!(desk.by_hand(), ["press 112,73", "type v"]);
    }
}

#[tokio::test(start_paused = true)]
async fn an_app_that_answers_slowly_is_given_more_time_before_it_is_called_incomplete() {
    let desk = start(Access::Unattended, None);
    desk.here("windows", json!({})).await.expect("lists");
    desk.helper.app().reads_in = 6000;
    let text = desk
        .here("look", json!({"window":"w1","screenshot":false}))
        .await
        .expect("a window");
    assert!(text.contains("Save"), "{text}");
    assert!(!text.contains("answered too slowly"), "{text}");
}

#[tokio::test(start_paused = true)]
async fn an_app_that_never_answers_in_full_is_not_waited_for_again_and_again() {
    let desk = start(Access::Unattended, None);
    desk.here("windows", json!({})).await.expect("lists");
    desk.helper.app().reads_in = u64::MAX;
    for _ in 0..2 {
        let text = desk
            .here("look", json!({"window":"w1","screenshot":false}))
            .await
            .expect("a window");
        assert!(text.contains("answered too slowly"), "{text}");
    }
    let patient = desk
        .helper
        .sent("get_window_state")
        .iter()
        .filter(|read| read["timeout_ms"].as_u64() > Some(4000))
        .count();
    assert_eq!(patient, 1);
}

#[tokio::test(start_paused = true)]
async fn measurements_do_not_publish_an_unrequested_picture() {
    for system in [System::Linux, System::Windows] {
        let desk = start_on(system, Access::Unattended, None);
        desk.here("windows", json!({})).await.unwrap();
        for (tool, arguments, want) in [
            ("look", json!({"window":"w1","screenshot":false}), false),
            ("look", json!({"window":"w1"}), true),
            (
                "look",
                json!({"window":"w1","area":{"x":0,"y":0,"width":80,"height":60},"screenshot":false}),
                true,
            ),
            (
                "act",
                json!({"window":"w1","steps":[{"do":"wait","ms":10}],"screenshot":true}),
                true,
            ),
            (
                "act",
                json!({"window":"w1","steps":[{"do":"wait","ms":10}],"screenshot":false}),
                false,
            ),
            (
                "act",
                json!({"window":"w1","steps":[{"do":"wait","ms":10}]}),
                false,
            ),
        ] {
            let Reply::Seen { text, picture } = desk
                .desk
                .run(
                    Origin::Here,
                    &ThreadId::from("t1"),
                    "Agent",
                    &command(tool, arguments),
                )
                .await
                .unwrap()
            else {
                panic!("a window observation")
            };
            assert_eq!(picture.is_some(), want, "{text}");
            if tool == "look" {
                assert_eq!(text.contains("Picture:"), want, "{text}");
            }
        }
    }
}
