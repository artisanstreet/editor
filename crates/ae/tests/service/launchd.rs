use super::{agent_runs, agent_text};
use std::path::Path;

#[test]
fn uninstall_recognises_only_the_agent_that_runs_this_forge() {
    let forge = Path::new("/Users/r&d/Library/Application Support/Artisan Street/Forge/forge");
    let agent = agent_text(forge, Some("/usr/bin:/opt/<tools>"));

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
    let agent = agent_text(forge, None);

    assert!(agent_runs(&agent, forge));
    assert!(!agent.contains("EnvironmentVariables"));
}
