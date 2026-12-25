use super::{agent_runs, agent_search_path, agent_text, job_pid, job_runs};
use std::path::Path;

const LOG: &str = "/Users/r&d/Library/Application Support/Artisan Street/Forge/data/forge.log";

const RUNNING_JOB: &str = "gui/501/com.artisanstreet.forge = {\n\tactive count = 1\n\tpath = /Users/a/Library/LaunchAgents/com.artisanstreet.forge.plist\n\ttype = LaunchAgent\n\tstate = running\n\n\tprogram = /Users/a/Forge/forge\n\targuments = {\n\t\t/Users/a/Forge/forge\n\t\t--log\n\t\t/Users/a/Forge/data/forge.log\n\t}\n\n\tdomain = gui/501 [100002]\n\tminimum runtime = 10\n\texit timeout = 30\n\truns = 2\n\tpid = 41034\n\timmediate reason = speculative\n\tforks = 1\n\tendpoints = {\n\t\t\"com.example\" = {\n\t\t\tpid = 7\n\t\t}\n\t}\n}\n";

const STOPPED_JOB: &str = "gui/501/com.artisanstreet.forge = {\n\tactive count = 0\n\ttype = LaunchAgent\n\tstate = not running\n\n\tprogram = /Users/a/Forge/forge\n\truns = 2\n\tlast exit code = 0\n}\n";

#[test]
fn uninstall_recognises_only_the_agent_that_runs_this_forge() {
    let forge = Path::new("/Users/r&d/Library/Application Support/Artisan Street/Forge/forge");
    let agent = agent_text(forge, Path::new(LOG), Some("/usr/bin:/opt/<tools>"));

    assert!(agent_runs(&agent, forge));
    assert!(!agent_runs(
        &agent,
        Path::new("/Users/someone-else/Library/Application Support/Artisan Street/Forge/forge")
    ));
    assert!(agent.contains("<string>/usr/bin:/opt/&lt;tools&gt;</string>"));
}

#[test]
fn an_agent_without_a_path_still_names_its_forge() {
    let forge = Path::new("/Applications/Forge/forge");
    let agent = agent_text(forge, Path::new(LOG), None);

    assert!(agent_runs(&agent, forge));
    assert!(!agent.contains("EnvironmentVariables"));
}

#[test]
fn an_agent_written_before_forge_was_supervised_is_still_recognised_and_keeps_its_path() {
    let forge = Path::new("/Users/a/Library/Application Support/Artisan Street/Forge/forge");
    let earlier = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key><string>com.artisanstreet.forge</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/Users/a/Library/Application Support/Artisan Street/Forge/forge</string>\n\t</array>\n\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key><string>/usr/local/bin:/opt/r&amp;d/bin</string>\n\t</dict>\n\t<key>RunAtLoad</key><true/>\n\t<key>ProcessType</key><string>Interactive</string>\n</dict>\n</plist>\n";

    assert!(agent_runs(earlier, forge));
    let path = agent_search_path(earlier);
    assert_eq!(path.as_deref(), Some("/usr/local/bin:/opt/r&d/bin"));
    let renewed = agent_text(forge, Path::new(LOG), path.as_deref());
    assert_eq!(agent_search_path(&renewed), path);
    assert!(agent_runs(&renewed, forge));
}

#[test]
fn the_login_started_forge_logs_to_the_file_status_points_at_and_restarts_only_after_a_crash() {
    let agent = agent_text(Path::new("/Applications/Forge/forge"), Path::new(LOG), None);

    assert!(
        agent.contains(
            "\t\t<string>/Applications/Forge/forge</string>\n\t\t<string>--log</string>\n\t\t<string>/Users/r&amp;d/Library/Application Support/Artisan Street/Forge/data/forge.log</string>\n\t</array>"
        ),
        "{agent}"
    );
    assert!(
        agent.contains(
            "<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key><false/>\n\t</dict>"
        ),
        "{agent}"
    );
}

#[test]
fn launchd_names_the_process_it_runs_and_none_for_a_job_that_stopped() {
    assert_eq!(job_pid(RUNNING_JOB), Some(41034));
    assert_eq!(job_pid(STOPPED_JOB), None);
    assert!(job_runs(RUNNING_JOB, Path::new("/Users/a/Forge/forge")));
    assert!(job_runs(STOPPED_JOB, Path::new("/Users/a/Forge/forge")));
    assert!(!job_runs(RUNNING_JOB, Path::new("/Users/b/Forge/forge")));
}
