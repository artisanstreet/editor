use forge_mcp::Tool;
use serde_json::{Value, json};

pub(crate) const INSTRUCTIONS: &str = "Use the artisan_browser MCP server to drive the user's browser with their logins through Artisan Editor for Browsers. \
Tabs are the handle: navigate without tab opens a new background tab in a group named after this thread and returns its id; pass that tab to every other tool. \
Give a tab a name to reopen it later without reloading. Never touch tabs you didn't open unless the user lent them (tabs lists both). \
Read pages with snapshot: it returns an outline whose refs (e12) click, fill, select, hover, scroll and wait_for take; take a new snapshot after the page changes, refs go stale. \
Use screenshot when layout or visuals matter. If a selector fails or a wait times out, check the current page with snapshot before retrying. \
When only the user can act (a sign-in you have no credentials for, 2FA, captcha, payment), call handoff with a short instruction and wait; never try to solve captchas. \
The user can have browsers on several computers. tabs lists them when there is more than one; pass browser to tabs or navigate to switch this thread to another, and tab ids belong to the browser they came from. \
Check tabs for waiting or running calls. Leave a handed-off tab alone until the handoff returns. \
allowed_origins and read_only on navigate limit a tab for the rest of its life. \
Idle tabs close after ten minutes unless opened with keep_open.";

fn tab() -> Value {
    json!({"type":"string","description":"Tab id from navigate or tabs (t123), or a name you gave a tab."})
}

fn browser() -> Value {
    json!({"type":"string","description":"Name or id of a browser that tabs lists. Switches this thread to it; leave it out to stay in the same browser."})
}

fn element() -> Value {
    json!({"type":"string","description":"Ref from the latest snapshot, like e12."})
}

#[expect(
    clippy::too_many_lines,
    reason = "one entry per browser tool, each with its schema"
)]
pub(crate) fn list() -> Vec<Tool> {
    vec![
        tool(
            "tabs",
            "List this thread's tabs and the tabs the user lent you, with url, title, name and whether a call or handoff is running in them.",
            || json!({"browser":browser()}),
            &[],
            true,
        ),
        tool(
            "navigate",
            "Open a page. Without tab, opens a new background tab and returns its id. With name, reuses this thread's tab of that name (no reload when the url is the same). allowed_origins, read_only and keep_open apply only when the tab is created. Waits for the page to load.",
            || {
                json!({
                    "url":{"type":"string","description":"http(s) address."},
                    "tab":tab(),
                    "name":{"type":"string","description":"A word naming a new tab, like mail or docs."},
                    "browser":browser(),
                    "allowed_origins":{"type":"array","items":{"type":"string"},"description":"Only these origins (https://example.com) may load in the tab, including after clicks and redirects."},
                    "read_only":{"type":"boolean","default":false,"description":"Refuse clicks, typing and eval in the tab."},
                    "keep_open":{"type":"boolean","default":false,"description":"Never close the tab as idle."}
                })
            },
            &["url"],
            false,
        ),
        tool(
            "history",
            "Go back, forward or reload.",
            || json!({"tab":tab(),"action":{"type":"string","enum":["back","forward","reload"]}}),
            &["tab", "action"],
            false,
        ),
        tool(
            "close",
            "Close a tab you opened, or return a lent tab to the user.",
            || json!({"tab":tab()}),
            &["tab"],
            false,
        ),
        tool(
            "snapshot",
            "Read the page as an accessibility outline. Interactive elements carry refs (e12) for the other tools. Older refs go stale.",
            || json!({"tab":tab(),"max_items":{"type":"integer","minimum":1,"maximum":4000,"default":400}}),
            &["tab"],
            true,
        ),
        tool(
            "click",
            "Click an element like a person would: scroll it into view and press the mouse at its centre.",
            || {
                json!({
                    "tab":tab(),
                    "ref":element(),
                    "button":{"type":"string","enum":["left","right","middle"],"default":"left"},
                    "count":{"type":"integer","minimum":1,"maximum":3,"default":1}
                })
            },
            &["tab", "ref"],
            false,
        ),
        tool(
            "hover",
            "Move the mouse over an element.",
            || json!({"tab":tab(),"ref":element()}),
            &["tab", "ref"],
            false,
        ),
        tool(
            "fill",
            "Replace the text of an input, text area or editable element; submit presses Enter afterwards.",
            || {
                json!({
                    "tab":tab(),
                    "ref":element(),
                    "text":{"type":"string"},
                    "submit":{"type":"boolean","default":false}
                })
            },
            &["tab", "ref", "text"],
            false,
        ),
        tool(
            "type",
            "Type text into the focused element.",
            || json!({"tab":tab(),"text":{"type":"string"}}),
            &["tab", "text"],
            false,
        ),
        tool(
            "press",
            "Press a key or chord: Enter, Escape, Tab, ArrowDown, ctrl+a, shift+Tab.",
            || json!({"tab":tab(),"key":{"type":"string"}}),
            &["tab", "key"],
            false,
        ),
        tool(
            "select",
            "Choose options of a select element by value or label.",
            || json!({"tab":tab(),"ref":element(),"values":{"type":"array","items":{"type":"string"},"minItems":1}}),
            &["tab", "ref", "values"],
            false,
        ),
        tool(
            "scroll",
            "Scroll an element into view (ref) or the page by dy pixels (positive is down).",
            || json!({"tab":tab(),"ref":element(),"dy":{"type":"integer"}}),
            &["tab"],
            false,
        ),
        tool(
            "wait_for",
            "Wait until text appears in the page, the url contains a string, or an element exists; gone waits for it to disappear instead.",
            || {
                json!({
                    "tab":tab(),
                    "text":{"type":"string"},
                    "url":{"type":"string"},
                    "ref":element(),
                    "gone":{"type":"boolean","default":false},
                    "timeout_ms":{"type":"integer","minimum":1,"maximum":60_000,"default":10_000}
                })
            },
            &["tab"],
            true,
        ),
        tool(
            "screenshot",
            "Capture the viewport, the full page, or one element (ref) as PNG.",
            || json!({"tab":tab(),"full_page":{"type":"boolean","default":false},"ref":element()}),
            &["tab"],
            true,
        ),
        tool(
            "eval",
            "Run JavaScript in the page with user approval. Promises are awaited. Prefer snapshot for accessible text and controls. Check for a missing element before reading its properties.",
            || json!({"tab":tab(),"expression":{"type":"string"}}),
            &["tab", "expression"],
            false,
        ),
        tool(
            "handoff",
            "Ask the user to do something themselves in the tab (sign in, 2FA, captcha, payment). Shows them a card with your message and waits until they continue, close the tab or time out.",
            || {
                json!({
                    "tab":tab(),
                    "message":{"type":"string","description":"What the user should do, in one sentence."},
                    "timeout_ms":{"type":"integer","minimum":1,"maximum":540_000,"default":300_000}
                })
            },
            &["tab", "message"],
            false,
        ),
    ]
}

fn tool(
    name: &'static str,
    description: &'static str,
    properties: fn() -> Value,
    required: &'static [&'static str],
    read_only: bool,
) -> Tool {
    Tool {
        name,
        description,
        properties,
        required,
        output_schema: None,
        read_only,
        destructive: false,
    }
}
