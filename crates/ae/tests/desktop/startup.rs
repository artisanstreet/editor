use super::{Keep, daemon, scheduled};
use std::path::Path;

fn keep(home: &str) -> Keep {
    Keep {
        user: "sam".into(),
        home: home.into(),
        search_path: Some("/opt/tools & more/bin:/usr/bin".into()),
        forge: format!("{home}/forge").into(),
        data: format!("{home}/data").into(),
        log: format!("{home}/forge.log").into(),
        process_record: format!("{home}/data/forge.pid").into(),
    }
}

#[test]
fn the_mac_entry_runs_the_protected_program_as_the_owner() {
    let text = daemon::plist(
        Path::new("/Library/PrivilegedHelperTools/A.app/service"),
        &keep("/Users/sam <x>"),
    );
    assert!(text.contains("<key>UserName</key><string>sam</string>"));
    assert!(text.contains(
        "<array>\n\t\t<string>/Library/PrivilegedHelperTools/A.app/service</string>\n\
         \t\t<string>keep-forge</string>\n\
         \t\t<string>/Users/sam &lt;x&gt;/forge</string>\n\
         \t\t<string>/Users/sam &lt;x&gt;/data</string>\n\
         \t\t<string>/Users/sam &lt;x&gt;/forge.log</string>\n\
         \t\t<string>/Users/sam &lt;x&gt;/data/forge.pid</string>\n\t</array>"
    ));
    assert!(text.contains("<key>PATH</key><string>/opt/tools &amp; more/bin:/usr/bin</string>"));
}

#[test]
fn the_windows_task_never_stores_a_password_and_keeps_paths_whole() {
    let script = scheduled::registration(
        Path::new(r"C:\Program Files\Artisan Remote Desktop\service.exe"),
        &keep(r"C:\Users\O'Neil Smith"),
    );
    assert!(script.contains("-UserId 'sam' -LogonType S4U -RunLevel Limited"));
    assert!(script.contains(r"-Execute 'C:\Program Files\Artisan Remote Desktop\service.exe'"));
    assert!(script.contains(
        r#"-Argument '"keep-forge" "C:\Users\O''Neil Smith/forge" "C:\Users\O''Neil Smith/data""#
    ));
}
