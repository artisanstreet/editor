use crate::{Broker, BrowserMcp, Peers};
use artisan_api::{BrowserConnection, Browsers};
use forge_mcp::machines::Machines;
use forge_mcp::{Content, ToolSet};
use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

const WITHIN: Duration = Duration::from_secs(10);

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

#[path = "browser_side.rs"]
mod browser_side;
use browser_side::{Browser, Share};

use test_support::replay::Parked;

struct Forge {
    _shutdown: tokio_util::sync::DropGuard,
    stop: tokio_util::sync::CancellationToken,
    _listener: tokio_util::sync::DropGuard,
    hub: forge_runs::Hub,
    broker: Broker,
    set: BrowserMcp,
    thread: artisan_api::ThreadId,
    later_by: Arc<std::sync::atomic::AtomicI64>,
    dir: tempfile::TempDir,
}

async fn forge() -> Forge {
    let dir = tempfile::tempdir().unwrap();
    let engine = Parked::ENGINE;
    let later_by = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let clock = Arc::clone(&later_by);
    let store = forge_store::Store::open_in(
        &dir.path().join("forge"),
        forge_store::Environment {
            clock: artisan_api::WallClock::new(move || {
                artisan_api::now() + clock.load(std::sync::atomic::Ordering::SeqCst)
            }),
            ..forge_store::Environment::system()
        },
    )
    .unwrap();
    let (harness, mut running) = Parked::install(dir.path());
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
        set: BrowserMcp::new(hub, Peers::new(Machines::Unenrolled, broker)),
        thread: thread.id,
        later_by,
        dir,
    }
}

async fn open(
    forge: &Forge,
    origin: Option<&str>,
) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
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

struct Socket {
    ws: Ws,
    keys: Option<crate::keys::Session>,
}

async fn extension(forge: &Forge) -> Socket {
    Socket {
        ws: open(forge, Some("chrome-extension://abcdefghijklmnop"))
            .await
            .unwrap(),
        keys: None,
    }
}

async fn say(socket: &mut Socket, frame: Value) {
    let text = frame.to_string();
    let message = match &mut socket.keys {
        Some(keys) => Message::binary(keys.seal(&text)),
        None => Message::text(text),
    };
    socket.ws.send(message).await.unwrap();
}

async fn hear(socket: &mut Socket) -> Value {
    tokio::time::timeout(WITHIN, async {
        loop {
            match socket.ws.next().await {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                Some(Ok(Message::Binary(sealed))) => {
                    let keys = socket
                        .keys
                        .as_mut()
                        .expect("Forge sealed a frame before the handshake finished");
                    return serde_json::from_str(&keys.open(sealed.to_vec()).unwrap()).unwrap();
                }
                Some(Ok(Message::Close(_))) | None => return json!({"type":"closed"}),
                Some(Ok(_)) => {}
                Some(Err(error)) => panic!("the browser's socket failed: {error}"),
            }
        }
    })
    .await
    .expect("the browser heard nothing from Forge")
}

struct Device {
    browser: Browser,
    forge: String,
}

fn code_key(code: &str) -> [u8; 32] {
    let normalised: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let mut key = [0_u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(200_000).unwrap(),
        b"artisan-browser/pair",
        normalised.as_bytes(),
        &mut key,
    );
    key
}

struct Pairing {
    socket: Socket,
    reply: Value,
    device: Device,
    honest: bool,
}

fn pair<'a>(
    forge: &'a Forge,
    code: &'a str,
    replaces: Option<&'a str>,
) -> futures::future::BoxFuture<'a, Pairing> {
    Box::pin(pair_inner(forge, code, replaces))
}

async fn pair_inner(forge: &Forge, code: &str, replaces: Option<&str>) -> Pairing {
    let mut socket = extension(forge).await;
    let browser = Browser::new();
    let share = Share::fresh();
    let key = code_key(code);
    say(
        &mut socket,
        json!({
            "type": "pair",
            "protocol": 2,
            "share": share.encoded(),
            "identity": browser.identity(),
            "code_proof": browser_side::code_proof(&key, &share, &browser),
            "name": "Personal laptop",
            "product": "Helium 138",
            "replaces": replaces,
        }),
    )
    .await;
    let reply = hear(&mut socket).await;
    if reply["type"] != "paired" {
        return Pairing {
            socket,
            reply,
            device: Device {
                browser,
                forge: String::new(),
            },
            honest: false,
        };
    }
    let accepted = browser_side::accept_paired(&key, share, &browser, &reply);
    let honest = accepted.session.is_some();
    socket.keys = accepted.session;
    Pairing {
        socket,
        reply,
        device: Device {
            browser,
            forge: accepted.forge,
        },
        honest,
    }
}

fn paired_replacing<'a>(
    forge: &'a Forge,
    replaces: Option<&'a str>,
) -> futures::future::BoxFuture<'a, (Socket, String, Device)> {
    Box::pin(paired_replacing_inner(forge, replaces))
}

async fn paired_replacing_inner(forge: &Forge, replaces: Option<&str>) -> (Socket, String, Device) {
    let code = forge.broker.pair_code().await.unwrap().code;
    let mut pairing = pair(forge, &code.to_lowercase(), replaces).await;
    assert_eq!(pairing.reply["type"], "paired", "{}", pairing.reply);
    assert!(
        pairing.honest,
        "Forge proves it knows the code before the browser trusts it"
    );
    let welcome = hear(&mut pairing.socket).await;
    assert_eq!(welcome["type"], "welcome", "{welcome}");
    (
        pairing.socket,
        pairing.reply["browser"].as_str().unwrap().to_owned(),
        pairing.device,
    )
}

fn paired(forge: &Forge) -> futures::future::BoxFuture<'_, (Socket, String, Device)> {
    paired_replacing(forge, None)
}

struct Hello {
    socket: Socket,
    forge_proved_itself: bool,
    reply: Value,
}

fn hello<'a>(
    forge: &'a Forge,
    browser: &'a str,
    device: &'a Device,
    product: &'a str,
) -> futures::future::BoxFuture<'a, Hello> {
    Box::pin(hello_inner(forge, browser, device, product))
}

async fn hello_inner(forge: &Forge, browser: &str, device: &Device, product: &str) -> Hello {
    let mut socket = extension(forge).await;
    let share = Share::fresh();
    say(
        &mut socket,
        json!({"type":"hello","protocol":2,"browser":browser,"share":share.encoded(),"product":product}),
    )
    .await;
    let challenge = hear(&mut socket).await;
    if challenge["type"] != "challenge" {
        return Hello {
            socket,
            forge_proved_itself: false,
            reply: challenge,
        };
    }
    let answer =
        browser_side::answer_challenge(&device.browser, browser, share, &device.forge, &challenge);
    say(
        &mut socket,
        json!({"type":"prove","signature":answer.signature}),
    )
    .await;
    socket.keys = Some(answer.session);
    let reply = hear(&mut socket).await;
    Hello {
        socket,
        forge_proved_itself: answer.forge_proved_itself,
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
    let code = forge.broker.pair_code().await.unwrap().code;
    let mut pairing = pair(&forge, &code, None).await;
    assert_eq!(pairing.reply["type"], "paired", "{}", pairing.reply);
    assert!(pairing.honest, "Forge proved it knew the code");
    assert_eq!(hear(&mut pairing.socket).await["type"], "welcome");
    let browser = pairing.reply["browser"].as_str().unwrap().to_owned();
    until(&forge, |browsers| {
        browsers.paired().iter().any(|paired| {
            paired.name == crate::presentation::fallback("Helium")
                && matches!(&paired.connection, BrowserConnection::Connected { product, .. } if product == "Helium 138")
        })
    })
    .await;
    let changes = forge.hub.store().subscribe_local_live();
    forge
        .later_by
        .fetch_add(1_000, std::sync::atomic::Ordering::SeqCst);
    let disconnected = forge.broker.now();
    drop(pairing.socket);
    until(&forge, |browsers| {
        browsers.paired().iter().any(|paired| matches!(paired.connection, BrowserConnection::Offline { last_seen } if last_seen >= disconnected))
    })
    .await;
    let again = hello(&forge, &browser, &pairing.device, "Helium 139").await;
    assert!(
        again.forge_proved_itself,
        "Forge proves who it is before the browser proves anything"
    );
    assert_eq!(again.reply["type"], "welcome", "{}", again.reply);
    until(&forge, |browsers| {
        browsers.paired().iter().any(|paired| {
            paired.id.as_str() == browser
                && matches!(&paired.connection, BrowserConnection::Connected { product, .. } if product == "Helium 139")
        })
    })
    .await;
    let mut offline = Vec::new();
    while let Ok(change) = changes.try_recv() {
        if let artisan_api::Event::Browsers { browsers, .. } = &change.event {
            for paired in browsers.paired() {
                if let BrowserConnection::Offline { last_seen } = paired.connection {
                    offline.push(last_seen);
                }
            }
        }
    }
    assert!(
        matches!(&offline[..], [last_seen] if *last_seen>=disconnected),
        "{offline:?}"
    );
    drop(again.socket);
    let code_is_spent = forge.broker.browsers().paired().len();
    let reused = pair(&forge, &code, None).await;
    assert_eq!(reused.reply["reason"], "bad_code", "{}", reused.reply);
    assert_eq!(forge.broker.browsers().paired().len(), code_is_spent);
}

#[test]
fn reconnecting_upgrades_a_named_pairing_and_preserves_its_identity_offline() {
    let identity = Browser::new().identity();
    let old = json!([{
        "id": "brw_mine",
        "name": "My custom name",
        "identity": identity,
        "paired_at": 12,
        "last_seen": 27
    }]);
    let mut pairings = crate::pairings::parse(&old.to_string()).unwrap();
    let name = "Helium Browser on DESKTOP-71328";
    let icon = artisan_api::BrowserIcon::from_rgba(vec![42; 48 * 48 * 4]).unwrap();
    pairings[0].identify(
        Some(crate::presentation::Presentation {
            name: name.to_owned(),
            icon: Some(icon.clone()),
        }),
        "Chrome 159",
    );
    let mut saved = serde_json::to_value(&pairings).unwrap();
    assert_eq!(saved[0]["identity"], identity);
    let mut reloaded = crate::pairings::parse(&saved.to_string()).unwrap();
    reloaded[0].identify(None, "Chrome 159");
    assert_eq!(reloaded[0].name, name);
    assert_eq!(reloaded[0].icon.as_ref(), Some(&icon));
    saved[0]["icon"] = json!("incomplete");
    let repaired = crate::pairings::parse(&saved.to_string()).unwrap();
    assert_eq!(repaired[0].identity, pairings[0].identity);
    assert!(repaired[0].icon.is_none());
}

#[tokio::test]
async fn forge_keeps_no_credential_a_thief_could_reconnect_with() {
    let forge = forge().await;
    let (_socket, browser, device) = paired(&forge).await;
    let stored = forge
        .hub
        .store()
        .secret(crate::broker::PAIRINGS_KEY)
        .await
        .unwrap()
        .unwrap();
    let stolen: Value = serde_json::from_str(&stored).unwrap();
    let identity = stolen[0]["identity"].as_str().unwrap().to_owned();
    let mut thief = extension(&forge).await;
    say(
        &mut thief,
        json!({"type":"hello","protocol":2,"browser":browser,"share":Share::fresh().encoded(),"product":"Helium 138"}),
    )
    .await;
    assert_eq!(hear(&mut thief).await["type"], "challenge");
    say(&mut thief, json!({"type":"prove","signature":identity})).await;
    let refused = hear(&mut thief).await;
    assert_eq!(
        refused["reason"], "bad_key",
        "the stored public key is no signature: {refused}"
    );
    let impostor = Device {
        browser: Browser::new(),
        forge: device.forge.clone(),
    };
    let wrong = hello(&forge, &browser, &impostor, "Helium 138").await;
    assert_eq!(wrong.reply["reason"], "bad_key", "{}", wrong.reply);
}

#[tokio::test]
async fn a_second_profile_with_the_same_pairing_takes_over_and_the_first_stops() {
    let forge = forge().await;
    let (mut first, browser, device) = paired(&forge).await;
    let second = hello(&forge, &browser, &device, "Helium 138").await;
    assert_eq!(second.reply["type"], "welcome");
    let told = hear(&mut first).await;
    assert_eq!(told["type"], "refused", "{told}");
    assert_eq!(told["reason"], "replaced", "{told}");
    assert_eq!(hear(&mut first).await["type"], "closed");
}

#[tokio::test]
async fn a_code_made_before_forge_restarts_still_pairs() {
    let forge = forge().await;
    let code = forge.broker.pair_code().await.unwrap().code;
    let successor = Broker::new(
        forge.hub.clone(),
        "127.0.0.1:0".parse().unwrap(),
        "test".to_owned(),
    );
    successor.load().await.unwrap();
    forge.stop.cancel();
    let stop = tokio_util::sync::CancellationToken::new();
    let _listener = stop.clone().drop_guard();
    tokio::spawn(crate::serve(
        successor.clone(),
        stop,
        tokio_util::task::TaskTracker::new(),
    ));
    let mut events = forge.hub.store().subscribe();
    while !matches!(successor.browsers(), Browsers::Listening { .. }) {
        tokio::time::timeout(WITHIN, events.recv())
            .await
            .unwrap()
            .unwrap();
    }
    let restarted = Forge {
        broker: successor.clone(),
        set: BrowserMcp::new(
            forge.hub.clone(),
            Peers::new(Machines::Unenrolled, successor),
        ),
        ..forge
    };
    let pairing = pair(&restarted, &code, None).await;
    assert_eq!(pairing.reply["type"], "paired", "{}", pairing.reply);
}

#[tokio::test]
async fn a_tampered_or_unsealed_frame_ends_the_connection() {
    let forge = forge().await;
    let (mut socket, _browser, _device) = paired(&forge).await;
    socket
        .ws
        .send(Message::text(json!({"type":"ping"}).to_string()))
        .await
        .unwrap();
    assert_eq!(hear(&mut socket).await["type"], "closed");
    let (mut socket, _browser, _device) = paired(&forge).await;
    let mut sealed = socket
        .keys
        .as_mut()
        .unwrap()
        .seal(&json!({"type":"ping"}).to_string());
    sealed[0] ^= 1;
    socket.ws.send(Message::binary(sealed)).await.unwrap();
    assert_eq!(hear(&mut socket).await["type"], "closed");
}

#[tokio::test]
async fn re_pairing_a_browser_replaces_its_old_pairing_and_keeps_its_threads() {
    let forge = forge().await;
    let (mut first, old, _device) = paired(&forge).await;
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
    let (mut again, new, _device) = paired_replacing(&forge, Some(&old)).await;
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
    let code = forge.broker.pair_code().await.unwrap().code;
    let guess = pair(&forge, "AAAA-AAAA", None).await;
    assert_eq!(guess.reply["reason"], "bad_code", "{}", guess.reply);
    let pairing = pair(&forge, &code, None).await;
    assert_eq!(
        pairing.reply["type"], "paired",
        "a wrong guess doesn't burn the real code: {}",
        pairing.reply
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
    let (_socket, browser, device) = paired(&forge).await;
    let elsewhere = Device {
        browser: Browser::new(),
        forge: Browser::new().identity(),
    };
    let impostor_forge = Device {
        browser: device.browser,
        forge: elsewhere.forge.clone(),
    };
    let checked = hello(&forge, &browser, &impostor_forge, "Helium 138").await;
    assert!(
        !checked.forge_proved_itself,
        "the browser tells a Forge it didn't pair with from its own"
    );
    let stranger = hello(&forge, "brw_unknown", &elsewhere, "Helium 138").await;
    assert_eq!(stranger.reply["reason"], "unpaired");
    let mut silent = extension(&forge).await;
    say(&mut silent, json!({"type":"ping"})).await;
    assert_eq!(hear(&mut silent).await["reason"], "malformed");
}

#[tokio::test]
async fn removing_a_browser_disconnects_it_and_its_key_stops_working() {
    let forge = forge().await;
    let (mut socket, browser, device) = paired(&forge).await;
    forge
        .broker
        .remove(&artisan_api::BrowserId::from(browser.as_str()))
        .await
        .unwrap();
    assert_eq!(hear(&mut socket).await["type"], "closed");
    assert_eq!(forge.broker.browsers().paired(), []);
    let again = hello(&forge, &browser, &device, "Helium 138").await;
    assert_eq!(again.reply["reason"], "unpaired");
}

fn text(contents: &[Content]) -> &str {
    match contents.first() {
        Some(Content::Text(text)) => text,
        other => panic!("expected text first, got {other:?}"),
    }
}

#[tokio::test]
async fn relative_scroll_reaches_the_browser_each_time_and_cannot_be_retried_as_a_read() {
    let forge = forge().await;
    let (mut socket, _browser, _device) = paired(&forge).await;
    let caller = forge_runs::GatewayCaller {
        thread: forge.thread.clone(),
        ended: tokio_util::sync::CancellationToken::new(),
        acting: forge_runs::Acting::Run {
            stopped: tokio_util::sync::CancellationToken::new(),
        },
    };
    let listed = forge_mcp::server::handle(
        &forge.set,
        &caller,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await
    .expect("list browser tools");
    let tools = listed["result"]["tools"]
        .as_array()
        .expect("the browser tool list");
    let annotations = |name: &str| {
        &tools
            .iter()
            .find(|tool| tool["name"] == name)
            .expect("listed browser tool")["annotations"]
    };
    assert_eq!(annotations("scroll")["readOnlyHint"], false);
    assert_eq!(annotations("scroll")["idempotentHint"], false);
    assert_eq!(annotations("snapshot")["readOnlyHint"], true);
    for _ in 0..2 {
        let set = forge.set.clone();
        let thread = forge.thread.clone();
        let scrolling = tokio::spawn(async move {
            set.call(&thread, "scroll", json!({"tab":"t7","dy":120}))
                .await
        });
        let call = hear(&mut socket).await;
        assert_eq!(call["command"], json!({"op":"scroll","tab":"t7","dy":120}));
        say(&mut socket,json!({"type":"result","id":call["id"],"ok":{"tab":"t7","url":"https://example.com","title":"Scrolled"}})).await;
        scrolling
            .await
            .expect("scroll task")
            .expect("page scrolled");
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
    let (mut socket, _browser, _device) = paired(&forge).await;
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
    let (_socket, _browser, _device) = paired(&forge).await;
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
    let (mut socket, _browser, _device) = paired(&forge).await;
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
    let (mut socket, _browser, _device) = paired(&forge).await;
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
async fn a_declined_editor_handoff_stays_declined_when_the_page_also_continues() {
    let forge = forge().await;
    let (mut socket, _browser, _device) = paired(&forge).await;
    let handing = forge.set.call(
        &forge.thread,
        "handoff",
        json!({"tab":"t1","message":"Review this page."}),
    );
    tokio::pin!(handing);
    let (call, card) = tokio::select! {
        _ = &mut handing => panic!("handoff ended before either decision"),
        pair = async { tokio::join!(hear(&mut socket),card_waiting(&forge)) } => pair,
    };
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
    say(&mut socket, json!({"type":"result","id":call["id"],"ok":{"tab":"t1","url":"u","title":"t","outcome":"continued"}})).await;
    socket.ws.close(None).await.unwrap();
    until(&forge, |browsers| {
        matches!(
            browsers.paired()[0].connection,
            BrowserConnection::Offline { .. }
        )
    })
    .await;
    let reply = tokio::time::timeout(WITHIN, handing)
        .await
        .unwrap()
        .unwrap();
    let stored = forge.hub.store().item(&card.id).await.unwrap().unwrap();
    assert_eq!(stored.status, artisan_api::Status::Declined);
    assert!(text(&reply).contains("declined"), "{}", text(&reply));
}

#[tokio::test]
async fn a_handoff_continued_in_the_page_settles_the_editor_card() {
    let forge = forge().await;
    let (mut socket, _browser, _device) = paired(&forge).await;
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
    use crate::wire::{
        CallId, FromBrowser, Introduction, ProveFrame, Refusal, ThreadRef, ToBrowser,
    };
    use artisan_api::{BrowserId, ThreadId};
    let wire: Value = serde_json::from_str(WIRE).expect("the wire contract is JSON");
    let v = |name: &str| wire["proofs"][name].as_str().unwrap().to_owned();
    let browser = BrowserId::from(v("browser").as_str());
    let thread = ThreadId::from("01a22d70-74c7-76a2-9e7d-c5209ffc68be");
    let tabs = crate::command::Command::parse("tabs", json!({})).expect("tabs takes no arguments");
    let (forge, forge_share, paired, forge_signature) = (
        v("forge"),
        v("forge_share"),
        v("paired"),
        v("forge_signature"),
    );
    let sent: Vec<Value> = [
        ToBrowser::Paired {
            browser: &browser,
            forge: &forge,
            share: &forge_share,
            proof: &paired,
        },
        ToBrowser::Challenge {
            share: &forge_share,
            signature: &forge_signature,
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
    let extension = wire["extension"]
        .as_array()
        .expect("extension frames are a list");
    for frame in &extension[..2] {
        assert!(
            matches!(
                Introduction::parse(&frame.to_string()),
                Introduction::Pair(_) | Introduction::Hello(_)
            ),
            "Forge reads {frame}"
        );
    }
    serde_json::from_str::<ProveFrame>(&extension[2].to_string())
        .expect("Forge reads the extension's prove frame");
    for frame in &extension[3..] {
        assert!(
            FromBrowser::parse(&frame.to_string()).is_ok(),
            "Forge reads {frame}"
        );
    }
}

#[test]
fn forge_and_the_extension_agree_on_every_proof_and_sealed_frame() {
    use crate::keys::{
        BROWSER_SIGNS, BrowserIdentity, CodeKey, FORGE_SIGNS, PairOffer, PeerShare, Session, Side,
        Transcript,
    };
    use base64::Engine as _;
    let wire: Value = serde_json::from_str(WIRE).expect("the wire contract is JSON");
    let v = |name: &str| wire["proofs"][name].as_str().unwrap().to_owned();
    let bytes = |name: &str| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(v(name))
            .unwrap()
    };
    let browser = artisan_api::BrowserId::from(v("browser").as_str());
    let key = CodeKey::new(code_key(&v("code")));
    assert_eq!(
        String::from(key.clone()),
        v("code_key"),
        "both sides stretch the code the same way"
    );
    let share = PeerShare::parse(&v("share")).unwrap();
    let identity = BrowserIdentity::parse(&v("identity")).unwrap();
    let offer = PairOffer {
        share: &share,
        identity: &identity,
    };
    assert!(offer.proven_by(&key, &v("pair")));
    assert!(!offer.proven_by(&key, &v("paired")));
    let settled = Transcript::of(
        "artisan-browser/2 paired",
        &[
            &bytes("share"),
            &bytes("identity"),
            browser.as_str().as_bytes(),
            &bytes("forge"),
            &bytes("forge_share"),
        ],
    );
    let mac = ring::hmac::sign(
        &ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &code_key(&v("code"))),
        settled.as_bytes(),
    );
    assert_eq!(
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.as_ref()),
        v("paired")
    );
    let hello = Transcript::of(
        "artisan-browser/2 hello",
        &[
            browser.as_str().as_bytes(),
            &bytes("identity"),
            &bytes("share"),
            &bytes("forge"),
            &bytes("forge_share"),
        ],
    );
    let verifies = |key: &str, prefix: &[u8], signature: &str| {
        ring::signature::UnparsedPublicKey::new(
            &ring::signature::ECDSA_P256_SHA256_FIXED,
            bytes(key),
        )
        .verify(&[prefix, hello.as_bytes()].concat(), &bytes(signature))
        .is_ok()
    };
    assert!(verifies("forge", FORGE_SIGNS, "forge_signature"));
    assert!(verifies("identity", BROWSER_SIGNS, "browser_signature"));
    assert!(!verifies("identity", FORGE_SIGNS, "browser_signature"));
    let mut forge_side = Session::derive(&bytes("secret"), &hello, Side::Forge);
    assert_eq!(
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(forge_side.seal(&v("welcome"))),
        v("sealed_welcome")
    );
    assert_eq!(forge_side.open(bytes("sealed_ping")).unwrap(), v("ping"));
    assert!(
        forge_side.open(bytes("sealed_ping")).is_err(),
        "a replayed frame doesn't open"
    );
}

#[tokio::test]
async fn a_script_runs_in_the_browser_only_after_the_user_allows_it() {
    let forge = forge().await;
    let (mut socket, _browser, _device) = paired(&forge).await;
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
    let (mut helium, helium_id, _device) = paired(&forge).await;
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

    let (mut chrome, chrome_id, _device) = paired(&forge).await;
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

    helium.ws.close(None).await.unwrap();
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
    let forge_mcp::Failure::Refused(message) = forge_mcp::ToolError::failure(&away) else {
        panic!("expected the browser choices in the refusal, got {away:?}");
    };
    let (reason, choices) = message
        .rsplit_once('\n')
        .expect("a refusal and browser choices");
    assert!(reason.contains("holds this thread's tabs"), "{reason}");
    let listing: Value = serde_json::from_str(choices).unwrap();
    let browsers = listing["browsers"].as_array().unwrap();
    let current = browsers
        .iter()
        .find(|entry| entry["in_use"] == true)
        .unwrap();
    let available = browsers
        .iter()
        .find(|entry| entry["connected"] == true)
        .unwrap();
    assert_eq!(current["id"], helium_id);
    assert_eq!(available["id"], chrome_id);
    say(&mut chrome, json!({"type":"ping"})).await;
    assert_eq!(
        hear(&mut chrome).await,
        json!({"type":"pong"}),
        "the other browser never got the thread's call"
    );
    let set = forge.set.clone();
    let thread = forge.thread.clone();
    let switch = available["id"].clone();
    let switched =
        tokio::spawn(async move { set.call(&thread, "tabs", json!({"browser":switch})).await });
    let call = hear(&mut chrome).await;
    say(
        &mut chrome,
        json!({"type":"result","id":call["id"],"ok":{"tabs":[]}}),
    )
    .await;
    switched.await.unwrap().unwrap();
}

#[tokio::test]
async fn an_identity_that_is_not_a_p256_point_is_refused_and_never_paired() {
    use base64::Engine as _;
    let forge = forge().await;
    let code = forge.broker.pair_code().await.unwrap().code;
    let key = code_key(&code);
    let share = Share::fresh();
    let off_curve = [[0x04_u8].as_slice(), &[7_u8; 64]].concat();
    let mut socket = extension(&forge).await;
    say(
        &mut socket,
        json!({
            "type": "pair",
            "protocol": 2,
            "share": share.encoded(),
            "identity": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&off_curve),
            "code_proof": browser_side::code_proof_for(&key, &share, &off_curve),
            "name": "Helium",
            "product": "Helium 138",
        }),
    )
    .await;
    let refused = hear(&mut socket).await;
    assert_eq!(refused["reason"], "malformed", "{refused}");
    assert_eq!(forge.broker.browsers().paired(), []);
    let honest = pair(&forge, &code, None).await;
    assert_eq!(honest.reply["type"], "paired", "{}", honest.reply);
}

#[tokio::test]
async fn an_introduction_without_a_protocol_is_refused() {
    let forge = forge().await;
    let code = forge.broker.pair_code().await.unwrap().code;
    let key = code_key(&code);
    let share = Share::fresh();
    let browser = Browser::new();
    let mut socket = extension(&forge).await;
    say(
        &mut socket,
        json!({
            "type": "pair",
            "share": share.encoded(),
            "identity": browser.identity(),
            "code_proof": browser_side::code_proof(&key, &share, &browser),
            "name": "Helium",
            "product": "Helium 138",
        }),
    )
    .await;
    let refused = hear(&mut socket).await;
    assert_eq!(refused["reason"], "malformed", "{refused}");
    assert_eq!(forge.broker.browsers().paired(), []);
}

#[tokio::test]
async fn a_thread_idle_for_an_hour_moves_to_a_connected_browser() {
    let forge = forge().await;
    let tabs = |forge: &Forge| {
        let set = forge.set.clone();
        let thread = forge.thread.clone();
        tokio::spawn(async move { set.call(&thread, "tabs", json!({})).await })
    };
    let (mut helium, _helium_id, _device) = paired(&forge).await;
    let first = tabs(&forge);
    let call = hear(&mut helium).await;
    say(
        &mut helium,
        json!({"type":"result","id":call["id"],"ok":{"tabs":[]}}),
    )
    .await;
    first.await.unwrap().unwrap();

    let (mut chrome, _chrome_id, _device) = paired(&forge).await;
    helium.ws.close(None).await.unwrap();
    until(&forge, |browsers| {
        browsers
            .paired()
            .iter()
            .filter(|browser| matches!(browser.connection, BrowserConnection::Connected { .. }))
            .count()
            == 1
    })
    .await;
    forge
        .later_by
        .store(61 * 60 * 1000, std::sync::atomic::Ordering::SeqCst);
    let later = tabs(&forge);
    let call = hear(&mut chrome).await;
    assert_eq!(
        call["type"], "call",
        "an hour later the thread uses the connected browser: {call}"
    );
    say(
        &mut chrome,
        json!({"type":"result","id":call["id"],"ok":{"tabs":[]}}),
    )
    .await;
    later.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_code_forge_cannot_spend_pairs_nothing_and_still_pairs_once_later() {
    let forge = forge().await;
    let code = forge.broker.pair_code().await.unwrap().code;
    let database =
        rusqlite::Connection::open(forge.dir.path().join("forge").join("forge.sqlite3")).unwrap();
    database
        .execute_batch(
            "CREATE TRIGGER spending_fails BEFORE UPDATE ON secrets
             WHEN NEW.key = 'browser_pair_codes'
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    let share = Share::fresh();
    let browser = Browser::new();
    let mut socket = extension(&forge).await;
    say(
        &mut socket,
        json!({
            "type": "pair",
            "protocol": 2,
            "share": share.encoded(),
            "identity": browser.identity(),
            "code_proof": browser_side::code_proof(&code_key(&code), &share, &browser),
            "name": "Helium",
            "product": "Helium 138",
        }),
    )
    .await;
    let ended = tokio::time::timeout(WITHIN, socket.ws.next())
        .await
        .expect("Forge kept the connection open");
    assert!(
        !matches!(ended, Some(Ok(Message::Text(_) | Message::Binary(_)))),
        "Forge answered a pairing it couldn't finish: {ended:?}"
    );
    assert!(
        forge.broker.browsers().paired().is_empty(),
        "a pairing whose code is still open was kept"
    );
    database
        .execute_batch("DROP TRIGGER spending_fails;")
        .unwrap();
    let retried = pair(&forge, &code, None).await;
    assert_eq!(retried.reply["type"], "paired", "{}", retried.reply);
    let reused = pair(&forge, &code, None).await;
    assert_eq!(reused.reply["reason"], "bad_code", "{}", reused.reply);
    assert_eq!(forge.broker.browsers().paired().len(), 1);
}

#[test]
fn bare_addresses_open_as_web_pages_and_other_schemes_are_refused() {
    let opened = |url: &str| {
        crate::command::Command::parse("navigate", json!({ "url": url }))
            .map(|command| serde_json::to_value(command).unwrap()["url"].clone())
    };
    assert_eq!(opened("example.com/a").unwrap(), "https://example.com/a");
    assert_eq!(opened("localhost:3000").unwrap(), "http://localhost:3000");
    assert_eq!(opened("[::1]/docs").unwrap(), "http://[::1]/docs");
    assert_eq!(opened("[::1]:3000").unwrap(), "http://[::1]:3000");
    assert_eq!(
        opened("example.com/?next=https://example.org").unwrap(),
        "https://example.com/?next=https://example.org"
    );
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
    let (mut socket, _browser, _device) = paired(&forge).await;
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
    let (mut socket, _browser, _device) = paired(&forge).await;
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
        json!({"type":"hello","protocol":1,"browser":"brw_x","nonce":"AAAA","product":"Chrome/138"}),
    )
    .await;
    assert_eq!(hear(&mut socket).await["reason"], "outdated");
}

#[tokio::test]
async fn runs_left_on_a_retired_forge_are_told_forge_is_updating() {
    let forge = forge().await;
    let (_socket, _browser, _device) = paired(&forge).await;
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
