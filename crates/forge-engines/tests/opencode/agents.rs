use super::*;

#[test]
fn a_server_keeps_its_provider_configuration_when_adding_the_approval_policy() {
    let root = tempfile::tempdir().unwrap();
    let agents = write_agents(root.path(), &[], None).unwrap();
    for (source, inherited) in [
        ("XDG_CONFIG_HOME", false),
        ("OPENCODE_CONFIG_DIR", false),
        ("OPENCODE_CONFIG", false),
        ("XDG_CONFIG_HOME", true),
    ] {
        let mut env = vec![(source.to_owned(), "providers".to_owned())];
        agent_config(&mut env, agents.path(), inherited);
        let entries: std::collections::BTreeMap<_, _> = env.into_iter().collect();
        assert_eq!(entries[source], "providers");
        let file = if source == "OPENCODE_CONFIG" || inherited {
            Path::new(&entries["OPENCODE_CONFIG_DIR"]).join("opencode.json")
        } else {
            assert_eq!(
                entries.contains_key("OPENCODE_CONFIG_DIR"),
                source == "OPENCODE_CONFIG_DIR"
            );
            PathBuf::from(&entries["OPENCODE_CONFIG"])
        };
        assert_eq!(file, agents.path().join("opencode.json"));
        assert!(file.is_file());
    }
}

#[test]
fn each_server_reads_its_own_agents_and_they_go_with_it() {
    let home = tempfile::tempdir().unwrap();
    let first = home.path().join("run-images/first");
    let second = home.path().join("run-images/second");
    let allowed = |agents: &AgentsDir| {
        let config: Value =
            serde_json::from_slice(&std::fs::read(agents.path().join("opencode.json")).unwrap())
                .unwrap();
        config["agent"][agent_name(Permissions::Auto)]["permission"]["external_directory"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|pattern| *pattern != "*")
            .cloned()
            .collect::<Vec<_>>()
    };

    let one = write_agents(home.path(), std::slice::from_ref(&first), None).unwrap();
    let two = write_agents(home.path(), std::slice::from_ref(&second), None).unwrap();

    assert_eq!(allowed(&one), [folder_pattern(&first)]);
    assert_eq!(allowed(&two), [folder_pattern(&second)]);
    let folder = one.path().to_path_buf();
    drop(one);
    assert!(!folder.exists(), "a finished server's agents are removed");
}

#[test]
fn the_sweep_removes_server_folders_this_process_does_not_own() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().join("opencode");
    let live = write_agents(&home, &[], None).unwrap();
    let parent = servers_folder(&home);
    let leftover = parent.join(format!("{SERVER_PREFIX}killed"));
    std::fs::create_dir_all(&leftover).unwrap();
    std::fs::write(leftover.join("opencode.json"), b"{}").unwrap();
    let unrelated = parent.join("kept");
    std::fs::create_dir_all(&unrelated).unwrap();

    assert_eq!(sweep_servers(&home).unwrap(), 1);

    assert!(
        !leftover.exists(),
        "a killed Forge's server folder survived"
    );
    assert!(
        live.path().join("opencode.json").exists(),
        "the sweep removed a live server's agents"
    );
    assert!(unrelated.exists());
}

#[cfg(unix)]
#[test]
fn the_sweep_counts_only_removals_and_goes_on_past_a_folder_it_cannot_remove() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().unwrap();
    let home = home.path().join("opencode");
    let parent = servers_folder(&home);
    let stuck = parent.join(format!("{SERVER_PREFIX}stuck"));
    let locked = stuck.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("opencode.json"), b"{}").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    let leftovers: Vec<_> = (0..4)
        .map(|index| parent.join(format!("{SERVER_PREFIX}killed-{index}")))
        .collect();
    for leftover in &leftovers {
        std::fs::create_dir_all(leftover).unwrap();
    }
    let stray = parent.join(format!("{SERVER_PREFIX}stray"));
    std::fs::write(&stray, b"not a folder").unwrap();

    let removed = sweep_servers(&home).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(removed, 5, "four folders and the stray file");
    assert!(leftovers.iter().all(|leftover| !leftover.exists()));
    assert!(!stray.exists(), "the stray file survived");
    assert!(
        stuck.exists(),
        "the locked folder could not have been removed"
    );
}

#[test]
fn limited_sessions_route_delegation_through_forge_for_both_access_levels() {
    let home = tempfile::tempdir().unwrap();
    let agents = write_agents(home.path(), &[], std::num::NonZeroU32::new(7)).unwrap();
    let config: Value =
        serde_json::from_slice(&std::fs::read(agents.path().join("opencode.json")).unwrap())
            .unwrap();
    for mode in [Permissions::Auto, Permissions::Full] {
        let agent = &config["agent"][agent_name(mode)];
        assert_eq!(agent["permission"]["subagent"], "deny");
        assert!(agent["prompt"].as_str().unwrap().contains("7 concurrent"));
    }
}

#[test]
fn shells_get_back_the_folders_the_user_had_before_forge_redirected_opencode() {
    let home = tempfile::tempdir().unwrap();
    let agents = write_agents(home.path(), &[], None).unwrap();
    let config: Value =
        serde_json::from_slice(&std::fs::read(agents.path().join("opencode.json")).unwrap())
            .unwrap();
    let plugin = &config["plugins"][0];
    assert!(
        agents
            .path()
            .join(plugin["package"].as_str().unwrap())
            .join("index.ts")
            .is_file(),
        "OpenCode ignores a configured plugin it can't find"
    );
    let redirected: Vec<(String, String)> =
        crate::engines::environment(artisan_api::EngineId::OpenCode, None, home.path())
            .into_iter()
            .filter(|(name, _)| name.starts_with("XDG_"))
            .collect();
    assert!(!redirected.is_empty());
    for (name, _) in redirected {
        assert_eq!(
            plugin["options"].get(&name),
            Some(&serde_json::json!(std::env::var(&name).ok())),
            "{name} would leak into the user's tools"
        );
    }
}
