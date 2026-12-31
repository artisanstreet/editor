use artisan_api::desktop::{
    Keyboard, Quality,
    shared::{
        Access, ClipboardText, ControlCommand, Display, DisplayId, EntryFailure, Event, Holder,
        HostPlatform, KeyChange, Modifiers, PhysicalKey, Refusal, Scene, Stage, Watch,
    },
};
use editor_core::{
    desktop::{Clip, Ended, Feed, Link, News, Order, Remote, Wish, connect},
    runtime::runtime,
};
use forge_desktop::shared::{Action, Admission, ClipboardItem};
use image::{Rgba, RgbaImage};
use std::time::{Duration, Instant};
use test_support::{
    editor::{
        desktop::{RemoteComputer, display},
        forge::TlsServer,
    },
    wait::{LIVENESS, wait_for, wait_until},
};

const KEY: &[u8] = include_bytes!("desktop/decoder/key.h264");
const DELTA: &[u8] = include_bytes!("desktop/decoder/delta.h264");

const WISH: Wish = Wish {
    display: None,
    quality: Quality::Clarity,
    mbps: None,
    keyboard: Keyboard::Native,
    watching: true,
};

struct Session {
    computer: RemoteComputer,
    remote: Remote,
    feed: Feed,
    heard: Vec<News>,
    _server: TlsServer,
}

enum Age {
    Current,
    Older,
}

fn screens() -> Vec<Display> {
    vec![
        display("Main", (0, 0), (300, 20), 100),
        display("Side", (300, 0), (10, 10), 200),
    ]
}

fn begin(access: Access, age: &Age, displays: Vec<Display>) -> Session {
    let runtime = runtime();
    let _inside = runtime.enter();
    let main = displays[0].clone();
    let computer = RemoteComputer::start(HostPlatform::Windows, access, displays);
    computer.draw(main.id, filled((main.pixels.width, main.pixels.height), 10));
    let router = match age {
        Age::Current => computer.router(),
        Age::Older => computer.older_router(),
    };
    let server = runtime.block_on(TlsServer::serve(router));
    let (remote, feed) = connect(server.client(), "Laptop".to_owned(), WISH);
    Session {
        computer,
        remote,
        feed,
        heard: Vec::new(),
        _server: server,
    }
}

fn open(age: &Age) -> Session {
    begin(Access::Unattended, age, screens())
}

fn filled(size: (u32, u32), shade: u8) -> RgbaImage {
    RgbaImage::from_pixel(size.0, size.1, Rgba([shade, shade, shade, 255]))
}

impl Session {
    fn hear<T>(&mut self, what: &str, mut find: impl FnMut(&News) -> Option<T>) -> T {
        wait_for(what, LIVENESS, || {
            self.heard.extend(self.feed.take());
            let index = self.heard.iter().position(|news| find(news).is_some())?;
            let found = find(&self.heard[index]);
            self.heard.drain(..=index);
            found
        })
    }

    fn painted(&mut self, wanted: DisplayId, shade: u8) {
        self.hear("the remote picture", |news| {
            if let News::Painted {
                display, patches, ..
            } = news
                && *display == wanted
            {
                patches
                    .values()
                    .any(|patch| patch.rgba[0] == shade)
                    .then_some(())
            } else {
                None
            }
        });
    }

    fn strike(&self, usage: u16) {
        for change in [KeyChange::Down, KeyChange::Up] {
            self.remote.send(Order::Input(Event::Key {
                key: PhysicalKey::try_from(usage).expect("a keyboard key"),
                change,
                modifiers: Modifiers::NONE,
            }));
        }
    }

    fn struck(&self, usage: u16) -> usize {
        self.computer
            .actions()
            .iter()
            .filter(|action| {
                matches!(action, Action::Key { key, change: KeyChange::Down } if key.usage() == usage)
            })
            .count()
    }
}

#[test]
fn a_viewer_sees_changes_and_moves_to_another_display() {
    let mut session = open(&Age::Current);
    let [main, side] = [DisplayId::stable("Main"), DisplayId::stable("Side")];
    session.hear("the computer", |news| {
        if let News::Connected(Link::Shared(host)) = news {
            (host.platform == HostPlatform::Windows).then_some(())
        } else {
            None
        }
    });
    session.painted(main, 10);
    session.computer.draw(main, filled((300, 20), 20));
    session.painted(main, 20);
    session.computer.draw(side, filled((10, 10), 30));
    session.remote.wish(Wish {
        display: Some(side),
        ..WISH
    });
    session.painted(side, 30);
    session.computer.change(|facts| {
        facts.displays = Some(
            artisan_api::desktop::shared::Displays::new(main, screens()[..1].to_vec())
                .expect("one display"),
        );
    });
    session.painted(main, 20);
}

#[test]
fn typing_does_not_wait_for_a_still_screen_to_change() {
    let mut session = open(&Age::Current);
    session.painted(DisplayId::stable("Main"), 10);
    let mut slowest = Duration::ZERO;
    for usage in 0x04..0x0c {
        let started = Instant::now();
        session.strike(usage);
        wait_until("the key to arrive", LIVENESS, || session.struck(usage) == 1);
        slowest = slowest.max(started.elapsed());
    }
    assert!(
        slowest < Duration::from_millis(400),
        "a key waited {slowest:?}"
    );
}

#[test]
fn a_lost_connection_resumes_the_session_without_typing_twice() {
    let mut session = open(&Age::Current);
    let main = DisplayId::stable("Main");
    session.painted(main, 10);
    let you = |news: &News| {
        if let News::Status(status) = news {
            Some(status.roster.you)
        } else {
            None
        }
    };
    session.strike(0x04);
    wait_until("the first key", LIVENESS, || session.struck(0x04) == 1);
    let before = session.hear("the viewer", you);
    session.computer.lose_answers(3);
    session.strike(0x05);
    session.hear("the interruption", |news| {
        matches!(news, News::Interrupted).then_some(())
    });
    session.computer.draw(main, filled((300, 20), 40));
    session.painted(main, 40);
    assert_eq!(session.hear("the same viewer", you), before);
    assert_eq!(session.struck(0x05), 1);
    let released = session
        .computer
        .actions()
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
        .count();
    assert_eq!(released, 2);
}

#[test]
fn the_person_at_the_computer_answers_before_anything_is_shown() {
    for (admission, admitted) in [(Admission::Approved, true), (Admission::Declined, false)] {
        let mut session = begin(Access::AskSomeone, &Age::Current, screens());
        let left = session.hear("the request", |news| {
            if let News::AwaitingApproval { seconds_left } = news {
                *seconds_left
            } else {
                None
            }
        });
        assert!((100..=120).contains(&left), "{left} seconds were left");
        session.computer.answer(admission);
        if admitted {
            session.painted(DisplayId::stable("Main"), 10);
        } else {
            session.hear("the refusal", |news| {
                matches!(
                    news,
                    News::Ended(Ended::Refused(Refusal::Entry(EntryFailure::Declined)))
                )
                .then_some(())
            });
        }
    }
}

fn controlled() -> Session {
    let mut session = open(&Age::Current);
    session.painted(DisplayId::stable("Main"), 10);
    session.remote.send(Order::Control(ControlCommand::Take));
    session.hear("control", |news| {
        if let News::Status(status) = news {
            (status.roster.holder == Holder::Participant(status.roster.you)).then_some(())
        } else {
            None
        }
    });
    session
}

#[test]
fn clipboard_escaping_can_exceed_the_wire_budget_without_closing_the_desktop() {
    use artisan_api::desktop::shared::{ClipboardFailure, Notice, TEXT_LIMIT};
    let mut session = controlled();
    let escaped = "\u{b}".repeat(700_000);
    assert!(escaped.len() < TEXT_LIMIT);
    let too_large = |news: &News| {
        matches!(news,News::Notices(notices) if notices.contains(&Notice::Clipboard(ClipboardFailure::TooLarge))).then_some(())
    };
    session
        .remote
        .send(Order::WriteClipboard(Clip::Text(escaped.clone())));
    session.hear("local refusal of the escaped clipboard write", too_large);
    assert_eq!(session.computer.clipboard(), None);
    session.computer.copy(ClipboardItem::Text(
        ClipboardText::try_from(escaped).expect("raw text within the clipboard limit"),
    ));
    session.remote.send(Order::ReadClipboard);
    session.hear("remote refusal of the escaped clipboard read", too_large);
    let ordinary = "a".repeat(TEXT_LIMIT);
    session
        .remote
        .send(Order::WriteClipboard(Clip::Text(ordinary.clone())));
    session.remote.send(Order::ReadClipboard);
    session.hear(
        "a full, unescaped clipboard transfer in the same session",
        |news| matches!(news,News::Clipboard(Clip::Text(text)) if text==&ordinary).then_some(()),
    );
    session.remote.send(Order::Input(Event::SecureAttention));
    wait_until("input still reaches the same computer", LIVENESS, || {
        session.computer.secure_attentions() == 1
    });
}

#[test]
fn control_scenes_clipboard_and_secure_attention_reach_the_other_side() {
    let mut session = controlled();
    let text = |text: &str| {
        ClipboardItem::Text(ClipboardText::try_from(text.to_owned()).expect("short text"))
    };
    session
        .remote
        .send(Order::WriteClipboard(Clip::Text("from here".into())));
    wait_until("the clipboard to arrive", LIVENESS, || {
        session.computer.clipboard() == Some(text("from here"))
    });
    session.computer.copy(ClipboardItem::Png(vec![1, 2, 3]));
    session.remote.send(Order::ReadClipboard);
    session.hear("the clipboard", |news| {
        if let News::Clipboard(Clip::Png(png)) = news {
            (png == &[1, 2, 3]).then_some(())
        } else {
            None
        }
    });
    session.remote.send(Order::Input(Event::SecureAttention));
    wait_until("Ctrl+Alt+Del", LIVENESS, || {
        session.computer.secure_attentions() == 1
    });
    session.computer.change(|facts| {
        facts.stage = Stage::Showing {
            scene: Scene::Locked,
            control: artisan_api::desktop::shared::Control::Possible,
        };
    });
    session.hear("the lock screen", |news| {
        if let News::Status(status) = news {
            matches!(
                status.stage,
                Stage::Showing {
                    scene: Scene::Locked,
                    ..
                }
            )
            .then_some(())
        } else {
            None
        }
    });
}

#[test]
fn a_paused_viewer_stops_receiving_pictures_and_continues_at_once() {
    let mut session = open(&Age::Current);
    let main = DisplayId::stable("Main");
    session.painted(main, 10);
    session.remote.wish(Wish {
        watching: false,
        ..WISH
    });
    wait_until("the pause", LIVENESS, || {
        session.computer.watched().last() == Some(&Watch::Paused)
    });
    session.computer.draw(main, filled((300, 20), 50));
    session.remote.wish(WISH);
    session.painted(main, 50);
}

#[test]
fn an_older_forge_is_viewed_and_controlled_through_its_own_protocol() {
    let mut session = open(&Age::Older);
    session.hear("the older computer", |news| {
        matches!(news, News::Connected(Link::Legacy)).then_some(())
    });
    session.hear("the picture", |news| {
        if let News::Painted { patches, .. } = news {
            patches[&(0, 0)].rgba.starts_with(&[10; 3]).then_some(())
        } else {
            None
        }
    });
    session.strike(0x04);
    wait_until("the key to arrive", LIVENESS, || session.struck(0x04) == 1);
    session.computer.copy(ClipboardItem::Text(
        ClipboardText::try_from("older".to_owned()).expect("short text"),
    ));
    session.remote.send(Order::ReadClipboard);
    session.hear("the clipboard", |news| {
        if let News::Clipboard(Clip::Text(text)) = news {
            (text == "older").then_some(())
        } else {
            None
        }
    });
}

#[test]
fn video_that_cannot_be_decoded_falls_back_to_pictures() {
    let main = display("Main", (0, 0), (65, 33), 100);
    let id = main.id;
    let mut session = begin(Access::Unattended, &Age::Current, vec![main]);
    session.painted(id, 10);
    session.computer.film(id, KEY.to_vec());
    let red = session.hear("the first frame", |news| {
        if let News::Filmed(film) = news {
            Some(film.rgba[0])
        } else {
            None
        }
    });
    assert!(red.abs_diff(0xc0) <= 6, "the first frame shows {red}");
    session.computer.film(id, DELTA.to_vec());
    session.hear("the next frame", |news| {
        if let News::Filmed(film) = news {
            (film.rgba[0].abs_diff(0x20) <= 6).then_some(())
        } else {
            None
        }
    });
    session.computer.draw(id, filled((65, 33), 60));
    session.painted(id, 60);
    session.computer.film(id, vec![0, 0, 0, 1, 0x65, 1, 2, 3]);
    session.painted(id, 9);
}
