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

    assert_eq!(sweep_servers(&home, remove_leftover).unwrap(), 1);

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

#[test]
fn the_sweep_continues_after_a_denied_removal_and_counts_only_successes() {
    let home = tempfile::tempdir().unwrap();
    let parent = servers_folder(home.path());
    let folders = ["one", "two"].map(|id| parent.join(format!("{SERVER_PREFIX}{id}")));
    for path in &folders {
        std::fs::create_dir_all(path).unwrap();
    }
    let stray = parent.join(format!("{SERVER_PREFIX}stray"));
    std::fs::write(&stray, b"not a folder").unwrap();
    let mut denied = None;
    let removed = sweep_servers(home.path(), |path| {
        if denied.is_none() && path.is_dir() {
            denied = Some(path.to_path_buf());
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        remove_leftover(path)
    })
    .unwrap();
    assert_eq!(removed, 2);
    let denied = denied.expect("the first folder could not be removed");
    for path in folders {
        assert_eq!(path.exists(), path == denied);
    }
    assert!(!stray.exists());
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
