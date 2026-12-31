use super::Keep;
use crate::service::escaped;
use std::path::Path;

pub(super) const LABEL: &str = "com.artisanstreet.forge.startup";

fn text(value: &str) -> String {
    format!("<string>{}</string>", escaped(value))
}

pub(super) fn plist(service: &Path, keep: &Keep) -> String {
    use std::fmt::Write as _;
    let mut arguments = String::new();
    for argument in std::iter::once(service.display().to_string()).chain(keep.arguments()) {
        writeln!(arguments, "\t\t{}", text(&argument))
            .expect("invariant: formatting a launch argument into a String cannot fail");
    }
    let search_path = keep
        .search_path
        .as_deref()
        .map_or_else(String::new, |path| {
            format!("\t\t<key>PATH</key>{}\n", text(path))
        });
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key><string>{LABEL}</string>\n\
         \t<key>UserName</key>{user}\n\
         \t<key>InitGroups</key><true/>\n\
         \t<key>ProgramArguments</key>\n\t<array>\n{arguments}\t</array>\n\
         \t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>HOME</key>{home}\n{search_path}\t</dict>\n\
         \t<key>RunAtLoad</key><true/>\n\
         \t<key>KeepAlive</key><true/>\n\
         \t<key>AbandonProcessGroup</key><true/>\n\
         \t<key>ThrottleInterval</key><integer>10</integer>\n\
         \t<key>ProcessType</key><string>Interactive</string>\n\
         </dict>\n</plist>\n",
        user = text(&keep.user),
        home = text(&keep.home.display().to_string()),
    )
}
