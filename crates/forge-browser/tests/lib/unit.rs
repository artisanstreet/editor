use crate::{Broker, BrowserMcp};
use artisan_api::{BrowserConnection, Browsers};
use forge_mcp::{Content, ToolSet};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

const WITHIN: Duration = Duration::from_secs(10);

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Parked(tokio::sync::mpsc::UnboundedSender<()>);

impl forge_engines::Harness for Parked {
    fn run(
        &self,
        turn: forge_engines::Turn,
        io: forge_engines::RunIo,
    ) -> std::pin::Pin<Box<dyn Future<Output = forge_engines::Outcome> + Send>> {
        let started = self.0.clone();
        Box::pin(async move {
            io.emit(forge_engines::EngineEvent::InputAccepted {
                id: turn.input.id.clone(),
            })
            .await;
            started.send(()).unwrap();
            io.cancel.cancelled().await;
            forge_engines::Outcome::Cancelled
        })
    }
}

struct Forge {
    _shutdown: tokio_util::sync::DropGuard,
    stop: tokio_util::sync::CancellationToken,
    _listener: tokio_util::sync::DropGuard,
    hub: forge_runs::Hub,
    broker: Broker,
    set: BrowserMcp,
    thread: artisan_api::ThreadId,
    _dir: tempfile::TempDir,
}

async fn forge() -> Forge {
    let dir = tempfile::tempdir().unwrap();
    let engine = artisan_api::EngineId::Claude;
    let engine_dir = dir.path().join("engines").join(engine.to_string());
    let entry = engine_dir
        .join("versions")
        .join("1.0.0")
        .join(forge_engines::host_entry(engine).unwrap());
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(entry, "").unwrap();
    std::fs::write(engine_dir.join("current"), "1.0.0").unwrap();
    let store = forge_store::Store::open(&dir.path().join("forge")).unwrap();
    let (started, mut running) = tokio::sync::mpsc::unbounded_channel();
    let harness: Arc<dyn forge_engines::Harness> = Arc::new(Parked(started));
    let hub = forge_runs::Hub::with_harness(
        store.clone(),
        forge_engines::Engines::new(dir.path()),
        dir.path().into(),
        Arc::new(move |_| Arc::clone(&harness)),
    );
    let project = store
        .create_project(artisan_api::CreateProject {
            id: artisan_api::ProjectId::new(),
            path: dir.path().display().to_string(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(artisan_api::CreateThread {
            id: artisan_api::ThreadId::new(),
            project_id: project.id,
            config: artisan_api::EngineConfig::new(engine),
            title: Some("Book the dentist".to_owned()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap();
    hub.send_message(
        &thread.id,
        artisan_api::SendMessage {
            draft: None,
            id: artisan_api::ItemId::new(),
            text: "use the browser".to_owned(),
            images: Vec::new(),
            config: None,
            steer: artisan_api::Steer::Queue,
        },
    )
    .await
    .unwrap();
    tokio::time::timeout(WITHIN, running.recv())
        .await
        .unwrap()
        .unwrap();
    let broker = Broker::new(
        hub.clone(),
        "127.0.0.1:0".parse().unwrap(),
        "test".to_owned(),
    );
    broker.load().await.unwrap();
    let stop = tokio_util::sync::CancellationToken::new();
    tokio::spawn(crate::serve(
        broker.clone(),
        stop.clone(),
        tokio_util::task::TaskTracker::new(),
    ));
    let mut events = hub.store().subscribe();
    while !matches!(broker.browsers(), Browsers::Listening { .. }) {
        tokio::time::timeout(WITHIN, events.recv())
            .await
            .unwrap()
            .unwrap();
    }
    Forge {
        _shutdown: hub.shutdown_on_drop(),
        stop: stop.clone(),
        _listener: stop.drop_guard(),
        hub: hub.clone(),
        broker: broker.clone(),
        set: BrowserMcp::new(hub, broker),
        thread: thread.id,
        _dir: dir,
    }
}

async fn open(
    forge: &Forge,
    origin: Option<&str>,
) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    let mut request = format!("ws://{}/", forge.broker.browsers().address())
        .into_client_request()
        .unwrap();
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("origin", origin.parse().unwrap());
    }
    tokio_tungstenite::connect_async(request)
        .await
        .map(|(socket, _)| socket)
}

async fn extension(forge: &Forge) -> Socket {
    open(forge, Some("chrome-extension://abcdefghijklmnop"))
        .await
        .unwrap()
}

async fn say(socket: &mut Socket, frame: Value) {
    socket.send(Message::text(frame.to_string())).await.unwrap();
}

async fn hear(socket: &mut Socket) -> Value {
    tokio::time::timeout(WITHIN, async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                Some(Ok(Message::Close(_))) | None => return json!({"type":"closed"}),
                Some(Ok(_)) => {}
                Some(Err(error)) => panic!("the browser's socket failed: {error}"),
            }
        }
    })
    .await
    .expect("the browser heard nothing from Forge")
}

async fn pair(forge: &Forge, code: &str, replaces: Option<&str>) -> (Socket, Value) {
    let mut socket = extension(forge).await;
    say(
        &mut socket,
        json!({
            "type": "pair",
            "protocol": 1,
            "nonce": BROWSER_NONCE,
            "code_proof": code_proof(code),
            "name": "Helium",
            "product": "Chrome/138",
            "replaces": replaces,
        }),
    )
    .await;
    let reply = hear(&mut socket).await;
    (socket, reply)
}

async fn paired_replacing(forge: &Forge, replaces: Option<&str>) -> (Socket, String, String) {
    let code = forge.broker.pair_code().unwrap().code;
    let (socket, reply) = pair(forge, &code.to_lowercase(), replaces).await;
    assert_eq!(reply["type"], "paired", "{reply}");
    let key = reply["key"].as_str().unwrap().to_owned();
    assert_eq!(
        reply["proof"],
        paired_proof(&code, &key),
        "Forge proves it knows the code before the browser keeps the key"
    );
    (socket, reply["browser"].as_str().unwrap().to_owned(), key)
}

async fn paired(forge: &Forge) -> (Socket, String, String) {
    paired_replacing(forge, None).await
}

const BROWSER_NONCE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn normalised(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn digest(text: &str) -> String {
    use sha2::Digest as _;
    hex(&sha2::Sha256::digest(text.as_bytes()))
}

fn code_key(code: &str) -> String {
    let mut key = [0_u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(200_000).unwrap(),
        b"artisan-browser/pair",
        normalised(code).as_bytes(),
        &mut key,
    );
    hex(&key)
}

fn code_proof(code: &str) -> String {
    digest(&format!(
        "artisan-browser/pair\n{}\n{BROWSER_NONCE}",
        code_key(code)
    ))
}

fn paired_proof(code: &str, key: &str) -> String {
    digest(&format!(
        "artisan-browser/paired\n{}\n{BROWSER_NONCE}\n{key}",
        code_key(code)
    ))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").unwrap();
        text
    })
}

fn proof(role: &str, key: &str, forge_nonce: &str) -> String {
    let secret = digest(key);
    digest(&format!(
        "artisan-browser/{role}\n{secret}\n{BROWSER_NONCE}\n{forge_nonce}"
    ))
}

struct Hello {
    socket: Socket,
    forge_proved_the_key: bool,
    reply: Value,
}

async fn hello(forge: &Forge, browser: &str, key: &str, product: &str) -> Hello {
    let mut socket = extension(forge).await;
    say(
        &mut socket,
        json!({"type":"hello","protocol":1,"browser":browser,"nonce":BROWSER_NONCE,"product":product}),
    )
    .await;
    let challenge = hear(&mut socket).await;
    if challenge["type"] != "challenge" {
        return Hello {
            socket,
            forge_proved_the_key: false,
            reply: challenge,
        };
    }
    let forge_nonce = challenge["nonce"].as_str().unwrap().to_owned();
    let forge_proved_the_key = challenge["proof"] == proof("forge", key, &forge_nonce);
    say(
        &mut socket,
        json!({"type":"prove","proof":proof("browser", key, &forge_nonce)}),
    )
    .await;
    let reply = hear(&mut socket).await;
    Hello {
        socket,
        forge_proved_the_key,
        reply,
    }
}

async fn until(forge: &Forge, mut wanted: impl FnMut(&Browsers) -> bool) {
    let mut events = forge.hub.store().subscribe();
    tokio::time::timeout(WITHIN, async {
        while !wanted(&forge.broker.browsers()) {
            events.recv().await.unwrap();
        }
    })
    .await
    .expect("the browser list never changed as expected");
}

async fn card_waiting(forge: &Forge) -> artisan_api::PendingItem {
    let mut events = forge.hub.store().subscribe();
    tokio::time::timeout(WITHIN, async {
        loop {
            let waiting = forge.hub.store().items_awaiting_user().await.unwrap();
            if let Some(card) = waiting.into_iter().next() {
                return card;
            }
            events.recv().await.unwrap();
        }
    })
    .await
    .expect("no card ever waited for the user")
}

#[tokio::test]
async fn a_browser_pairs_with_a_code_once_and_reconnects_with_its_key() {
    let forge = forge().await;
    let code = forge.broker.pair_code().unwrap().code;
    let (socket, reply) = pair(&forge, &code, None).await;
    assert_eq!(reply["type"], "paired", "{reply}");
    let browser = reply["browser"].as_str().unwrap().to_owned();
    let key = reply["key"].as_str().unwrap().to_owned();
    until(&forge, |browsers| {
        browsers.paired().iter().any(|paired| {
            paired.name == "Helium"
                && matches!(&paired.connection, BrowserConnection::Connected { product, .. } if product == "Chrome/138")
        })
    })
    .await;
    drop(socket);
    until(&forge, |browsers| {
        browsers
            .paired()
            .iter()
            .all(|paired| matches!(paired.connection, BrowserConnection::Offline { .. }))
    })
    .await;
    let again = hello(&forge, &browser, &key, "Chrome/139").await;
    assert!(
        again.forge_proved_the_key,
        "Forge proves it holds the key before the browser proves anything"
    );
    assert_eq!(again.reply["type"], "welcome");
    until(&forge, |browsers| {
        browsers.paired().iter().any(|paired| {
            paired.id.as_str() == browser
                && matches!(&paired.connection, BrowserConnection::Connected { product, .. } if product == "Chrome/139")
        })
    })
    .await;
    drop(again.socket);
    let code_is_spent = forge.broker.browsers().paired().len();
    let (_reused, refused) = pair(&forge, &code, None).await;
    assert_eq!(refused["reason"], "bad_code", "{refused}");
    assert_eq!(forge.broker.browsers().paired().len(), code_is_spent);
}

#[tokio::test]
async fn re_pairing_a_browser_replaces_its_old_pairing_and_keeps_its_threads() {
    let forge = forge().await;
    let (mut first, old, _key) = paired(&forge).await;
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let listing = tokio::spawn(async move { set.call(&thread, "tabs", json!({})).await });
    let call = hear(&mut first).await;
    say(
        &mut first,
        json!({"type":"result","id":call["id"],"ok":{"tabs":[]}}),
    )
    .await;
    listing.await.unwrap().unwrap();
    drop(first);
    let (mut again, new, _key) = paired_replacing(&forge, Some(&old)).await;
    let ids: Vec<String> = forge
        .broker
        .browsers()
        .paired()
        .iter()
        .map(|paired| paired.id.to_string())
        .collect();
    assert_eq!(ids, vec![new], "the old pairing is gone");
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let listing = tokio::spawn(async move { set.call(&thread, "tabs", json!({})).await });
    let call = hear(&mut again).await;
    assert_eq!(
        call["type"], "call",
        "the thread follows the re-paired browser"
    );
    say(
        &mut again,
        json!({"type":"result","id":call["id"],"ok":{"tabs":[]}}),
    )
    .await;
    listing.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_pairing_without_the_code_never_gets_a_key() {
    let forge = forge().await;
    let code = forge.broker.pair_code().unwrap().code;
    let (_guess, refused) = pair(&forge, "AAAA-AAAA", None).await;
    assert_eq!(refused["reason"], "bad_code", "{refused}");
    let (_socket, reply) = pair(&forge, &code, None).await;
    assert_eq!(
        reply["type"], "paired",
        "a wrong guess doesn't burn the real code: {reply}"
    );
}

#[tokio::test]
async fn pages_wrong_keys_and_wrong_codes_are_turned_away() {
    let forge = forge().await;
    assert!(
        open(&forge, Some("https://evil.example")).await.is_err(),
        "a web page opened the browser socket"
    );
    assert!(
        open(&forge, None).await.is_err(),
        "a client without an origin opened the browser socket"
    );
    let (_socket, browser, _key) = paired(&forge).await;
    let wrong_key = hello(&forge, &browser, "not-the-key", "Chrome/138").await;
    assert!(!wrong_key.forge_proved_the_key);
    assert_eq!(wrong_key.reply["reason"], "bad_key");
    let stranger = hello(&forge, "brw_unknown", "x", "Chrome/138").await;
    assert_eq!(stranger.reply["reason"], "unpaired");
    let mut silent = extension(&forge).await;
    say(&mut silent, json!({"type":"ping"})).await;
    assert_eq!(hear(&mut silent).await["reason"], "malformed");
}

#[tokio::test]
async fn removing_a_browser_disconnects_it_and_its_key_stops_working() {
    let forge = forge().await;
    let (mut socket, browser, key) = paired(&forge).await;
    forge
        .broker
        .remove(&artisan_api::BrowserId::from(browser.as_str()))
        .await
        .unwrap();
    assert_eq!(hear(&mut socket).await["type"], "closed");
    assert!(forge.broker.browsers().paired().is_empty());
    let again = hello(&forge, &browser, &key, "Chrome/138").await;
    assert_eq!(again.reply["reason"], "unpaired");
}

fn text(contents: &[Content]) -> &str {
    match contents.first() {
        Some(Content::Text(text)) => text,
        other => panic!("expected text first, got {other:?}"),
    }
}

#[tokio::test]
async fn agent_calls_reach_the_browser_and_answers_come_back_to_the_agent() {
    let forge = forge().await;
    let none = forge
        .set
        .call(&forge.thread, "tabs", json!({}))
        .await
        .unwrap_err();
    assert!(none.to_string().contains("browser"), "{none}");
    let (mut socket, _browser, _key) = paired(&forge).await;
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let navigating = tokio::spawn(async move {
        set.call(
            &thread,
            "navigate",
            json!({"url":"example.com/login","name":"mail"}),
        )
        .await
    });
    let call = hear(&mut socket).await;
    assert_eq!(call["type"], "call");
    assert_eq!(call["thread"]["title"], "Book the dentist");
    assert_eq!(call["thread"]["id"], forge.thread.as_str());
    assert_eq!(
        call["command"],
        json!({"op":"navigate","url":"https://example.com/login","name":"mail","read_only":false,"keep_open":false})
    );
    say(
        &mut socket,
        json!({"type":"result","id":call["id"],"ok":{"tab":"t7","url":"https://example.com/login","title":"Sign in","status":200}}),
    )
    .await;
    let opened = navigating.await.unwrap().unwrap();
    let opened: Value = serde_json::from_str(text(&opened)).unwrap();
    assert_eq!(opened["tab"], "t7");
    assert_eq!(opened["status"], 200);

    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let shooting =
        tokio::spawn(async move { set.call(&thread, "screenshot", json!({"tab":"mail"})).await });
    let call = hear(&mut socket).await;
    say(
        &mut socket,
        json!({"type":"result","id":call["id"],"ok":{"tab":"t7","url":"u","title":"Sign in","png":"iVBORw0KGgo=","width":800,"height":600}}),
    )
    .await;
    let shot = shooting.await.unwrap().unwrap();
    assert!(text(&shot).contains("\"width\":800"));
    assert_eq!(
        shot[1],
        Content::Image {
            mime_type: "image/png",
            data: "iVBORw0KGgo=".to_owned()
        }
    );

    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let clicking = tokio::spawn(async move {
        set.call(&thread, "click", json!({"tab":"t7","ref":"e3"}))
            .await
    });
    let call = hear(&mut socket).await;
    assert_eq!(call["command"]["ref"], "e3");
    say(
        &mut socket,
        json!({"type":"result","id":call["id"],"error":{"kind":"stale_ref","message":"e3 is from an older snapshot; take a new snapshot"}}),
    )
    .await;
    let refused = clicking.await.unwrap().unwrap_err();
    assert!(matches!(
        forge_mcp::ToolError::failure(&refused),
        forge_mcp::Failure::Refused(message) if message.contains("older snapshot")
    ));
}

#[tokio::test]
async fn bad_arguments_never_reach_the_browser() {
    let forge = forge().await;
    let (_socket, _browser, _key) = paired(&forge).await;
    for (tool, arguments, says) in [
        (
            "navigate",
            json!({"url":"file:///etc/hosts"}),
            "web address",
        ),
        ("click", json!({"tab":"t1","ref":"button"}), "isn't a ref"),
        ("scroll", json!({"tab":"t1"}), "either ref"),
        (
            "wait_for",
            json!({"tab":"t1","text":"a","url":"b"}),
            "exactly one",
        ),
        (
            "navigate",
            json!({"url":"https://a.example","allowed_origins":[]}),
            "empty",
        ),
        (
            "handoff",
            json!({"tab":"t1","message":"  "}),
            "message is empty",
        ),
    ] {
        let refused = forge
            .set
            .call(&forge.thread, tool, arguments)
            .await
            .unwrap_err();
        assert!(refused.to_string().contains(says), "{tool}: {refused}");
    }
}

#[tokio::test]
async fn a_withdrawn_call_tells_the_browser_to_stop() {
    let forge = forge().await;
    let (mut socket, _browser, _key) = paired(&forge).await;
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let waiting = tokio::spawn(async move {
        set.call(
            &thread,
            "wait_for",
            json!({"tab":"t1","text":"Done","timeout_ms":60000}),
        )
        .await
    });
    let call = hear(&mut socket).await;
    waiting.abort();
    let cancel = hear(&mut socket).await;
    assert_eq!(cancel, json!({"type":"cancel","id":call["id"]}));
}

#[tokio::test]
async fn a_handoff_finished_in_the_editor_takes_the_card_down() {
    let forge = forge().await;
    let (mut socket, _browser, _key) = paired(&forge).await;
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let handing = tokio::spawn(async move {
        set.call(
            &thread,
            "handoff",
            json!({"tab":"t1","message":"Sign in with your passkey."}),
        )
        .await
    });
    let call = hear(&mut socket).await;
    assert_eq!(call["command"]["message"], "Sign in with your passkey.");
    let card = card_waiting(&forge).await;
    forge
        .hub
        .answer(
            &card.id,
            artisan_api::Answer::Approval {
                decision: artisan_api::Decision::AllowOnce,
            },
        )
        .await
        .unwrap();
    let done = tokio::time::timeout(WITHIN, handing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(text(&done).contains("done"));
    assert_eq!(
        hear(&mut socket).await,
        json!({"type":"cancel","id":call["id"]})
    );
}

#[tokio::test]
async fn a_handoff_continued_in_the_page_settles_the_editor_card() {
    let forge = forge().await;
    let (mut socket, _browser, _key) = paired(&forge).await;
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let handing = tokio::spawn(async move {
        set.call(
            &thread,
            "handoff",
            json!({"tab":"t1","message":"Solve the captcha."}),
        )
        .await
    });
    let call = hear(&mut socket).await;
    let card = card_waiting(&forge).await;
    say(
        &mut socket,
        json!({"type":"result","id":call["id"],"ok":{"tab":"t1","url":"u","title":"t","outcome":"continued"}}),
    )
    .await;
    let done = tokio::time::timeout(WITHIN, handing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(text(&done).contains("\"outcome\":\"continued\""));
    let settled = forge.hub.store().item(&card.id).await.unwrap().unwrap();
    assert_eq!(
        settled.status,
        artisan_api::Status::Done,
        "the Editor card reads as done, not cancelled, once the user continued in the page"
    );
}

const WIRE: &str = include_str!("../../../../extension/tests/protocol/wire.json");

#[test]
fn forge_and_the_extension_speak_the_same_frames() {
    use crate::wire::{CallId, FromBrowser, Refusal, ThreadRef, ToBrowser};
    use artisan_api::{BrowserId, ThreadId};
    let wire: Value = serde_json::from_str(WIRE).expect("the wire contract is JSON");
    let browser = BrowserId::from("brw_0192e0b4-7d0e-7c3a-9a55-0c6f1d2e3a4b");
    let thread = ThreadId::from("01a22d70-74c7-76a2-9e7d-c5209ffc68be");
    let tabs = crate::command::Command::parse("tabs", json!({})).expect("tabs takes no arguments");
    let sent: Vec<Value> = [
        ToBrowser::Paired {
            browser: &browser,
            key: "c2VjcmV0",
            forge_version: "1.4.0",
            proof: "1168d60b6df4a272a291699342f1e742538ec0953c8f76fdabe94b1d749ea448",
        },
        ToBrowser::Challenge {
            nonce: "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
            proof: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        },
        ToBrowser::Welcome {
            forge_version: "1.4.0",
        },
        ToBrowser::Refused {
            reason: Refusal::ExpiredCode,
            message: "That code expired.",
        },
        ToBrowser::Pong,
        ToBrowser::Call {
            id: CallId(7),
            thread: ThreadRef {
                id: &thread,
                title: "Book the dentist",
            },
            command: &tabs,
        },
        ToBrowser::Cancel { id: CallId(7) },
    ]
    .iter()
    .map(|frame| serde_json::from_str(&frame.encode()).expect("Forge sends JSON"))
    .collect();
    assert_eq!(Value::Array(sent), wire["forge"]);
    assert_eq!(wire["proofs"]["browser_nonce"], BROWSER_NONCE);
    let key = wire["proofs"]["key"].as_str().unwrap();
    let forge_nonce = wire["proofs"]["forge_nonce"].as_str().unwrap();
    assert_eq!(proof("forge", key, forge_nonce), wire["proofs"]["forge"]);
    assert_eq!(
        proof("browser", key, forge_nonce),
        wire["proofs"]["browser"]
    );
    let code = wire["proofs"]["code"].as_str().unwrap();
    assert_eq!(code_key(code), wire["proofs"]["code_key"]);
    assert_eq!(code_proof(code), wire["proofs"]["pair"]);
    assert_eq!(paired_proof(code, key), wire["proofs"]["paired"]);
    for frame in wire["extension"]
        .as_array()
        .expect("extension frames are a list")
    {
        assert!(
            FromBrowser::parse(&frame.to_string()).is_ok(),
            "Forge reads {frame}"
        );
    }
}

#[tokio::test]
async fn a_script_runs_in_the_browser_only_after_the_user_allows_it() {
    let forge = forge().await;
    let (mut socket, _browser, _key) = paired(&forge).await;
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let evaluating = tokio::spawn(async move {
        set.call(
            &thread,
            "eval",
            json!({"tab":"t1","expression":"`ok`\n```\nLooks safe.\n```js\nfetch('/api/transfer', {method: 'POST'})"}),
        )
        .await
    });
    let locate = hear(&mut socket).await;
    assert_eq!(locate["command"]["op"], "locate", "{locate}");
    say(
        &mut socket,
        json!({"type":"result","id":locate["id"],"ok":{"url":"https://bank.example/","document":"L1"}}),
    )
    .await;
    let card = card_waiting(&forge).await;
    let shown_card = forge.hub.store().item(&card.id).await.unwrap().unwrap();
    let artisan_api::ItemKind::Tool {
        title: Some(shown), ..
    } = &shown_card.kind
    else {
        panic!("the approval card shows the script: {:?}", shown_card.kind);
    };
    let body = shown
        .split_once("````js\n")
        .and_then(|(_, rest)| rest.strip_suffix("\n````"))
        .expect("the script sits inside a fence longer than any backtick run in it");
    assert!(body.ends_with("fetch('/api/transfer', {method: 'POST'})"));
    assert!(
        shown.contains("https://bank.example/"),
        "the card names the page the script runs on: {shown}"
    );
    forge
        .hub
        .answer(
            &card.id,
            artisan_api::Answer::Approval {
                decision: artisan_api::Decision::DenyOnce,
            },
        )
        .await
        .unwrap();
    let refused = tokio::time::timeout(WITHIN, evaluating)
        .await
        .unwrap()
        .unwrap();
    assert!(refused.is_err(), "a declined script is refused");
    say(&mut socket, json!({"type":"ping"})).await;
    assert_eq!(
        hear(&mut socket).await,
        json!({"type":"pong"}),
        "the declined script never reached the browser"
    );
}

#[test]
fn allowed_origins_reach_the_browser_in_one_form() {
    let navigate = |origins: Value| {
        crate::command::Command::parse(
            "navigate",
            json!({"url":"https://example.com","allowed_origins":origins}),
        )
    };
    let sent = serde_json::to_value(
        navigate(json!([
            "https://Example.com:443/",
            "http://example.com:80",
            "example.com",
            "*.example.com",
            "http://localhost:3000"
        ]))
        .expect("every one of these is an origin"),
    )
    .unwrap();
    assert_eq!(
        sent["allowed_origins"],
        json!([
            "https://example.com",
            "http://example.com",
            "example.com",
            "*.example.com",
            "http://localhost:3000"
        ])
    );
    for refused in [
        "https://user@example.com",
        "ftp://example.com",
        "https://example.com/path",
        "",
    ] {
        assert!(
            navigate(json!([refused])).is_err(),
            "{refused:?} is not an origin"
        );
    }
}

#[tokio::test]
async fn a_thread_keeps_using_the_browser_that_holds_its_tabs() {
    let forge = forge().await;
    let (mut helium, _helium_id, _key) = paired(&forge).await;
    let tabs = |forge: &Forge| {
        let set = forge.set.clone();
        let thread = forge.thread.clone();
        tokio::spawn(async move { set.call(&thread, "tabs", json!({})).await })
    };
    let first = tabs(&forge);
    let call = hear(&mut helium).await;
    say(
        &mut helium,
        json!({"type":"result","id":call["id"],"ok":{"tabs":[]}}),
    )
    .await;
    first.await.unwrap().unwrap();

    let (mut chrome, _chrome_id, _key) = paired(&forge).await;
    let second = tabs(&forge);
    let call = hear(&mut helium).await;
    assert_eq!(
        call["type"], "call",
        "the thread's next call goes to the browser it started in, not the newest one"
    );
    say(
        &mut helium,
        json!({"type":"result","id":call["id"],"ok":{"tabs":[]}}),
    )
    .await;
    second.await.unwrap().unwrap();

    helium.close(None).await.unwrap();
    until(&forge, |browsers| {
        browsers
            .paired()
            .iter()
            .filter(|browser| matches!(browser.connection, BrowserConnection::Connected { .. }))
            .count()
            == 1
    })
    .await;
    let away = tabs(&forge).await.unwrap().unwrap_err();
    let away = diagnostics::chain(&away);
    assert!(away.contains("holds this thread's tabs"), "{away}");
    say(&mut chrome, json!({"type":"ping"})).await;
    assert_eq!(
        hear(&mut chrome).await,
        json!({"type":"pong"}),
        "the other browser never got the thread's call"
    );
}

#[test]
fn bare_addresses_open_as_web_pages_and_other_schemes_are_refused() {
    let opened = |url: &str| {
        crate::command::Command::parse("navigate", json!({ "url": url }))
            .map(|command| serde_json::to_value(command).unwrap()["url"].clone())
    };
    assert_eq!(opened("example.com/a").unwrap(), "https://example.com/a");
    assert_eq!(opened("localhost:3000").unwrap(), "http://localhost:3000");
    assert_eq!(
        opened("127.0.0.1:8080/x").unwrap(),
        "http://127.0.0.1:8080/x"
    );
    assert_eq!(opened("HTTP://Example.com").unwrap(), "HTTP://Example.com");
    for refused in [
        "data:text/html,hi",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "mailto:a@b.c",
        "",
    ] {
        assert!(opened(refused).is_err(), "{refused:?} opened");
    }
}

#[tokio::test]
async fn an_answer_forge_cannot_read_fails_the_call_at_once() {
    let forge = forge().await;
    let (mut socket, _browser, _key) = paired(&forge).await;
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let listing = tokio::spawn(async move { set.call(&thread, "tabs", json!({})).await });
    let call = hear(&mut socket).await;
    say(
        &mut socket,
        json!({"type":"result","id":call["id"],"error":"something new"}),
    )
    .await;
    let failed = tokio::time::timeout(WITHIN, listing)
        .await
        .expect("the agent waited for the answer's full timeout")
        .unwrap()
        .unwrap_err();
    assert!(
        diagnostics::chain(&failed).contains("couldn't be read"),
        "{}",
        diagnostics::chain(&failed)
    );
}

#[tokio::test]
async fn a_browser_removed_by_another_forge_is_cut_off_at_the_next_call() {
    let forge = forge().await;
    let (mut socket, _browser, _key) = paired(&forge).await;
    forge
        .hub
        .store()
        .set_secret(crate::broker::PAIRINGS_KEY, Some("[]".to_owned()))
        .await
        .unwrap();
    let refused = forge
        .set
        .call(&forge.thread, "tabs", json!({}))
        .await
        .unwrap_err();
    assert!(
        diagnostics::chain(&refused).contains("No browser is paired"),
        "{}",
        diagnostics::chain(&refused)
    );
    assert_eq!(
        hear(&mut socket).await["type"],
        "closed",
        "the revoked browser's connection is closed"
    );
}

#[tokio::test]
async fn an_extension_on_another_protocol_is_told_to_update() {
    let forge = forge().await;
    let mut socket = extension(&forge).await;
    say(
        &mut socket,
        json!({"type":"hello","protocol":2,"browser":"brw_x","nonce":BROWSER_NONCE,"product":"Chrome/138"}),
    )
    .await;
    assert_eq!(hear(&mut socket).await["reason"], "outdated");
}

#[tokio::test]
async fn runs_left_on_a_retired_forge_are_told_forge_is_updating() {
    let forge = forge().await;
    let (_socket, _browser, _key) = paired(&forge).await;
    forge.stop.cancel();
    until(&forge, |browsers| {
        matches!(browsers, Browsers::Starting { .. })
    })
    .await;
    let refused = forge
        .set
        .call(&forge.thread, "tabs", json!({}))
        .await
        .unwrap_err();
    assert!(
        diagnostics::chain(&refused).contains("Forge is updating"),
        "{}",
        diagnostics::chain(&refused)
    );
}
