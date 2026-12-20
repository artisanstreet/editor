use editor_aqua::shell::browser::{Browser, Engine, desktop_entry, names, pick, program_of};
use std::path::PathBuf;

fn browser(name: &str, program: &str, handler: Option<&str>) -> Browser {
    Browser {
        name: name.to_owned(),
        engine: Engine::Chromium,
        program: PathBuf::from(program),
        arguments: Vec::new(),
        https_handler: handler.map(str::to_owned),
    }
}

#[test]
fn the_program_is_read_from_quoted_and_bare_open_commands() {
    assert_eq!(
        program_of(
            r#""C:\Users\s\AppData\Local\imput\Helium\Application\chrome.exe" --single-argument %1"#
        ),
        Some(PathBuf::from(
            r"C:\Users\s\AppData\Local\imput\Helium\Application\chrome.exe"
        ))
    );
    assert_eq!(
        program_of(r"C:\Program Files\Mozilla Firefox\firefox.exe -osint -url %1"),
        Some(PathBuf::from(
            r"C:\Program Files\Mozilla Firefox\firefox.exe"
        ))
    );
    assert_eq!(program_of("  "), None);
}

#[test]
fn the_named_browser_wins_then_the_system_default_then_the_first() {
    let installed = || {
        vec![
            browser("Google Chrome", "chrome.exe", Some("ChromeHTML")),
            browser("Helium", "helium/chrome.exe", Some("HeliumHTM.X")),
            browser("Microsoft Edge", "msedge.exe", Some("MSEdgeHTM")),
        ]
    };
    let name = |preferred, default| pick(installed(), preferred, default).map(|found| found.name);
    assert_eq!(
        name(Some("helium"), Some("MSEdgeHTM")).as_deref(),
        Some("Helium")
    );
    assert_eq!(
        name(None, Some("msedgehtm")).as_deref(),
        Some("Microsoft Edge")
    );
    assert_eq!(
        name(Some("Not installed"), Some("MSEdgeHTM")).as_deref(),
        Some("Microsoft Edge")
    );
    assert_eq!(name(None, None).as_deref(), Some("Google Chrome"));
    assert_eq!(pick(Vec::new(), Some("Helium"), None), None);
}

const CHROME: &str = "[Desktop Entry]
Name=Google Chrome
Name[nb]=Google Chrome (norsk)
Exec=/usr/bin/google-chrome-stable %U
MimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;
Categories=Network;WebBrowser;

[Desktop Action new-window]
Name=New Window
Exec=/usr/bin/google-chrome-stable --new-window
";

fn search(id: &str, entry: &str) -> (PathBuf, Vec<String>) {
    let browser = desktop_entry::browser(id, entry).unwrap();
    let arguments = browser.search_arguments("  fuzzy\n  finder ");
    (browser.program, arguments)
}

#[test]
fn a_search_goes_to_the_linux_browsers_own_search_engine() {
    let chrome = desktop_entry::browser("google-chrome.desktop", CHROME).unwrap();
    assert_eq!(chrome.name, "Google Chrome");
    assert_eq!(
        search("google-chrome.desktop", CHROME),
        (
            PathBuf::from("/usr/bin/google-chrome-stable"),
            vec!["? fuzzy finder".to_owned()]
        )
    );
    let browser = |exec: &str| {
        format!(
            "[Desktop Entry]\nName=Web\nExec={exec}\nMimeType=x-scheme-handler/https;\nCategories=WebBrowser;\n"
        )
    };
    assert_eq!(
        search(
            "org.mozilla.firefox.desktop",
            &browser(
                "/usr/bin/flatpak run --branch=stable --file-forwarding org.mozilla.firefox @@u %u @@"
            )
        ),
        (
            PathBuf::from("/usr/bin/flatpak"),
            [
                "run",
                "--branch=stable",
                "--file-forwarding",
                "org.mozilla.firefox",
                "-search",
                "fuzzy finder"
            ]
            .map(str::to_owned)
            .to_vec()
        )
    );
    assert_eq!(
        search(
            "web.desktop",
            &browser(r#""/opt/My Browsers/helium" --class=100%% %U"#)
        ),
        (
            PathBuf::from("/opt/My Browsers/helium"),
            vec!["--class=100%".to_owned(), "? fuzzy finder".to_owned()]
        )
    );
    assert_eq!(
        search(
            "org.gnome.Epiphany.desktop",
            &browser("/home/zen/bin/epiphany %U")
        ),
        (
            PathBuf::from("/home/zen/bin/epiphany"),
            vec!["https://www.google.com/search?q=fuzzy%20finder".to_owned()]
        )
    );
}

#[test]
fn applications_that_are_not_browsers_are_never_offered_for_search() {
    for entry in [
        CHROME.replace("Categories=Network;WebBrowser;", "Categories=Development;"),
        CHROME.replace("x-scheme-handler/https;", ""),
        CHROME.replace("Categories=", "Hidden=true\nCategories="),
    ] {
        assert_eq!(desktop_entry::browser("app.desktop", &entry), None);
    }
}

#[test]
fn the_default_browser_is_read_from_the_default_applications_only() {
    assert_eq!(
        desktop_entry::default_handlers(
            "[Added Associations]\nx-scheme-handler/https=other.desktop;\n\n\
             [Default Applications]\ntext/html=editor.desktop\n\
             x-scheme-handler/https=gone.desktop;firefox.desktop;\n"
        ),
        ["gone.desktop", "firefox.desktop"]
    );
    assert!(desktop_entry::default_handlers("[Default Applications]\n").is_empty());
}

#[test]
fn installed_browsers_are_offered_once_each_in_alphabetical_order() {
    let installed = [
        browser("Microsoft Edge", "msedge.exe", Some("MSEdgeHTM")),
        browser("Helium", "helium/chrome.exe", Some("HeliumHTM.X")),
        browser("helium", "per-user/helium/chrome.exe", None),
        browser("  ", "nameless.exe", None),
        browser("firefox", "firefox.exe", Some("FirefoxURL")),
    ];
    assert_eq!(names(&installed), ["firefox", "Helium", "Microsoft Edge"]);
}
