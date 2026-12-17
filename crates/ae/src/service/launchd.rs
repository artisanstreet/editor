use std::path::{Path, PathBuf};

pub(crate) const LABEL: &str = "com.artisanstreet.forge";
const NO_SUCH_DOMAIN: i32 = 112;
const NO_SUCH_SERVICE: i32 = 113;

pub(crate) fn agent_path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"))
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn program_entry(forge: &Path) -> String {
    format!("<string>{}</string>", escaped(&forge.to_string_lossy()))
}

pub(crate) fn agent_text(forge: &Path, path: Option<&str>) -> String {
    let environment = path.map_or_else(String::new, |path| {
        format!(
            "\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key><string>{}</string>\n\t</dict>\n",
            escaped(path)
        )
    });
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key><string>{LABEL}</string>\n\
         \t<key>ProgramArguments</key>\n\t<array>\n\t\t{program}\n\t</array>\n\
         {environment}\
         \t<key>RunAtLoad</key><true/>\n\
         \t<key>ProcessType</key><string>Interactive</string>\n\
         </dict>\n</plist>\n",
        program = program_entry(forge),
    )
}

pub(crate) fn agent_runs(text: &str, forge: &Path) -> bool {
    let program = program_entry(forge);
    text.lines()
        .map(str::trim)
        .skip_while(|line| *line != "<key>ProgramArguments</key>")
        .nth(2)
        .is_some_and(|line| line == program)
}

pub(crate) const fn means_not_loaded(print_exit_code: i32) -> bool {
    matches!(print_exit_code, NO_SUCH_DOMAIN | NO_SUCH_SERVICE)
}

pub(crate) fn job_runs(job: &str, forge: &Path) -> bool {
    let program = format!("program = {}", forge.display());
    job.lines().any(|line| line.trim() == program)
}

#[cfg(test)]
#[path = "../../tests/service/launchd.rs"]
mod tests;
