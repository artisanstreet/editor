#[path = "../../src/shell/application/browser_history.rs"]
mod history;

use artisan_api::ThreadId;
use editor_core::{HostId, Screen, SettingsPage};
use history::{Address, ParseRouteError, Route, Write};

fn thread(host: &str, id: &str) -> Route {
    Route::Thread {
        host: HostId(host.to_owned()),
        thread: ThreadId(id.to_owned()),
    }
}

#[test]
fn a_shared_thread_address_opens_that_thread() {
    let route = Route::parse("?gallery&thread=forge-1/0193a.b_c&source-drawer=1").unwrap();
    assert_eq!(route, thread("forge-1", "0193a.b_c"));
    assert_eq!(
        route.opening(),
        Some(Screen::Thread {
            host: HostId("forge-1".to_owned()),
            thread: ThreadId("0193a.b_c".to_owned()),
        })
    );
    assert_eq!(Route::parse("?gallery").unwrap(), Route::Workspace);
    assert_eq!(Route::parse("").unwrap().opening(), None);
}

#[test]
fn a_malformed_thread_address_is_refused() {
    for (search, error) in [
        (
            "?thread=forge",
            ParseRouteError::Shape {
                value: "forge".to_owned(),
            },
        ),
        (
            "?thread=/t",
            ParseRouteError::Shape {
                value: "/t".to_owned(),
            },
        ),
        (
            "?thread=h/",
            ParseRouteError::Shape {
                value: "h/".to_owned(),
            },
        ),
        (
            "?thread=h/t/x",
            ParseRouteError::Characters {
                value: "h/t/x".to_owned(),
            },
        ),
        (
            "?thread=h/t%2F",
            ParseRouteError::Characters {
                value: "h/t%2F".to_owned(),
            },
        ),
    ] {
        assert_eq!(Route::parse(search), Err(error), "{search}");
    }
}

#[test]
fn the_address_names_the_open_thread_and_keeps_page_flags() {
    let open = Route::of(&Screen::Thread {
        host: HostId("h".to_owned()),
        thread: ThreadId("t".to_owned()),
    });
    assert_eq!(
        open.href("/", "?gallery&thread=old/one&source-drawer=1", "#top"),
        "/?gallery&source-drawer=1&thread=h/t#top"
    );
    assert_eq!(open.href("/", "", ""), "/?thread=h/t");
    let new_thread = Route::of(&Screen::NewThread {
        host: HostId("h".to_owned()),
        project: None,
    });
    assert_eq!(new_thread.href("/", "?thread=h/t", ""), "/");
    assert_eq!(new_thread.href("/", "?gallery&thread=h/t", ""), "/?gallery");
    let address = open.href("/", "?gallery", "");
    let search = address.trim_start_matches('/');
    assert_eq!(Route::parse(search).unwrap(), open);
    assert_eq!(
        Route::of(&Screen::Settings(SettingsPage::General)),
        Route::Workspace
    );
}

#[test]
fn a_reloaded_thread_address_waits_for_sign_in_and_then_stays() {
    let wanted = thread("h", "t");
    let (address, write) = Address::Awaiting(wanted.clone()).observe(Route::Workspace, false);
    assert_eq!(
        write,
        Write::Keep,
        "restoring must not erase the shared thread"
    );
    assert_eq!(address, Address::Awaiting(wanted.clone()));
    let (address, write) = address.observe(wanted.clone(), true);
    assert_eq!(
        (address.clone(), write),
        (Address::Showing(wanted), Write::Keep)
    );
    let other = thread("h", "u");
    let (address, write) = address.observe(other.clone(), true);
    assert_eq!(
        write,
        Write::Push(other.clone()),
        "opening a thread adds a history entry"
    );
    let (_, write) = address.observe(other, true);
    assert_eq!(write, Write::Keep);
}

#[test]
fn back_and_forward_never_add_history_entries() {
    assert_eq!(Route::Workspace.screen(), Screen::Home);
    assert_eq!(
        thread("h", "t").screen(),
        Screen::Thread {
            host: HostId("h".to_owned()),
            thread: ThreadId("t".to_owned()),
        }
    );
    let popped = Address::Awaiting(thread("h", "t"));
    let (_, write) = popped.observe(thread("h", "t"), true);
    assert_eq!(write, Write::Keep);
    let (address, write) = popped.observe(Route::Workspace, true);
    assert_eq!(
        write,
        Write::Replace(Route::Workspace),
        "a thread the Editor could not open is replaced, not pushed"
    );
    assert_eq!(address, Address::Showing(Route::Workspace));
}
