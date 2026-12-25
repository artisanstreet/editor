use artisan_api::activity::{App, MemoryCall, Target};
use std::borrow::Cow;

pub(super) fn words(target: &Target<'_>) -> (Cow<'static, str>, String) {
    match target.memory() {
        Some(MemoryCall::Check) => return ("Checking".into(), "memory".to_owned()),
        Some(MemoryCall::Read(names)) => {
            return (
                "Reading".into(),
                match names.as_slice() {
                    [name] => format!("memory {name}"),
                    names => format!("memories {}", names.join(", ")),
                },
            );
        }
        Some(MemoryCall::Make) => return ("Making".into(), memory_label(target)),
        Some(MemoryCall::Forget) => return ("Forgetting".into(), memory_label(target)),
        None => {}
    }
    if let Some((app, tool)) = target.own() {
        return match app {
            App::Editor => editor_words(tool),
            App::Browser => browser_words(tool),
            App::Computer => computer_words(tool),
        };
    }
    let object = match (target.server(), target.tool()) {
        ("", "") => "an MCP tool".to_owned(),
        ("", tool) => tool.to_owned(),
        (server, "") => server_label(server),
        (server, tool) => format!("{tool} in {}", server_label(server)),
    };
    ("Calling".into(), object)
}

fn memory_label(target: &Target<'_>) -> String {
    target
        .memory_name()
        .map_or_else(|| "a memory".to_owned(), |name| format!("memory {name}"))
}

fn browser_words(tool: &str) -> (Cow<'static, str>, String) {
    let (verb, object) = match tool {
        "click" => ("Clicking", "on the page"),
        "close" => ("Closing", "a tab"),
        "eval" => ("Running", "a script on the page"),
        "fill" => ("Filling", "in a field"),
        "handoff" => ("Waiting", "for you in the browser"),
        "history" => ("Going", "through the tab's history"),
        "hover" => ("Pointing", "at the page"),
        "navigate" => ("Opening", "a page"),
        "press" => ("Pressing", "a key"),
        "screenshot" => ("Taking", "a screenshot of the page"),
        "scroll" => ("Scrolling", "the page"),
        "select" => ("Choosing", "an option"),
        "snapshot" => ("Reading", "the page"),
        "tabs" => ("Reading", "the open tabs"),
        "type" => ("Typing", "on the page"),
        "wait_for" => ("Waiting", "for the page"),
        _ => ("Using", "the browser"),
    };
    (verb.into(), object.to_owned())
}

fn computer_words(tool: &str) -> (Cow<'static, str>, String) {
    let (verb, object) = match tool {
        "act" => ("Using", "an app"),
        "clipboard" => ("Using", "the clipboard"),
        "handoff" => ("Waiting", "for you at the computer"),
        "input" => ("Using", "the mouse and keyboard"),
        "launch" | "open" => ("Opening", "an app"),
        "look" => ("Looking", "at a window"),
        "screen" => ("Looking", "at the screen"),
        "screenshot" => ("Taking", "a screenshot"),
        "window" => ("Arranging", "a window"),
        "windows" => ("Reading", "the open windows"),
        "zoom" => ("Zooming", "in on the screen"),
        _ => ("Using", "the computer"),
    };
    (verb.into(), object.to_owned())
}

fn editor_words(tool: &str) -> (Cow<'static, str>, String) {
    let (verb, rest) = tool.split_once('_').unwrap_or((tool, ""));
    let object: Vec<&str> = rest
        .split('_')
        .map(|word| match word {
            "host" => "computer",
            "hosts" => "computers",
            "mcp" => "MCP",
            word => word,
        })
        .collect();
    let verb = match verb {
        "" => return ("Using".into(), "Artisan".to_owned()),
        "list" | "get" => "Reading".into(),
        "grep" => "Searching".into(),
        "set" => "Setting".into(),
        "cancel" => "Cancelling".into(),
        verb => format!("{}ing", capitalized(verb.strip_suffix('e').unwrap_or(verb))).into(),
    };
    (verb, object.join(" "))
}

fn server_label(server: &str) -> String {
    if server.eq_ignore_ascii_case("github") {
        return "GitHub".to_owned();
    }
    capitalized(server)
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}
