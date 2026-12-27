use super::*;

#[test]
fn browsing_skills_picks_up_an_edit_with_the_same_length_and_timestamp() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("ship");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("SKILL.md");
    let settings = Customisation {
        skills_dir: root.path().to_owned(),
        ..Customisation::default()
    };
    let browse = || skill_catalog(&[], &settings).unwrap();
    fs::write(&file, "---\ndescription: Open\n---\n").unwrap();
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let first = browse();
    assert_eq!(first[0].name, "ship");
    assert_eq!(first[0].description, "Open");
    assert_eq!(browse(), first);
    fs::write(&file, "---\ndescription: Send\n---\n").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(browse()[0].description, "Send");
    fs::write(&file, "---\nname: [broken]\n---\n").unwrap();
    assert!(browse().is_empty());
}

#[test]
fn invalid_native_metadata_is_never_adoptable() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let native = home.join(".claude/skills/broken");
    fs::create_dir_all(&native).unwrap();
    fs::write(
        native.join("SKILL.md"),
        "---\nname: [not a scalar]\ndescription: bad\n---\n",
    )
    .unwrap();
    let customisation = Customisation {
        skills_dir: directory.path().join("managed"),
        ..Default::default()
    };
    let homes = [(EngineId::Claude, Some(home))];
    assert_eq!(
        skill_catalog(&homes, &customisation).unwrap(),
        <[CatalogSkill; 0]>::default()
    );
    let digest = measure_inner(&native, false).unwrap().0;
    adopt_skill(&homes, &customisation, &discovered_id("broken", &digest))
        .expect_err("a broken discovered skill is not adopted");
    assert!(!customisation.skills_dir.exists());
    assert!(native.is_dir());
}

#[test]
fn the_catalog_counts_nested_files_without_directories_or_copy_markers() {
    let folder = tempfile::tempdir().unwrap();
    let skill = folder.path().join("deploy");
    fs::create_dir_all(skill.join("scripts")).unwrap();
    let header = "---\nname: deploy\ndescription: Ship\n---\n";
    let script = "echo deploy";
    fs::write(skill.join("SKILL.md"), header).unwrap();
    fs::write(skill.join("scripts/run.sh"), script).unwrap();
    fs::write(skill.join(COPY_MARKER), "local bookkeeping").unwrap();
    let settings = Customisation {
        skills_dir: folder.path().to_owned(),
        ..Customisation::default()
    };
    let deploy = skill_catalog(&[], &settings)
        .unwrap()
        .into_iter()
        .find(|skill| skill.name == "deploy")
        .unwrap();
    assert_eq!(deploy.file_count, 2);
    assert_eq!(deploy.byte_count, (header.len() + script.len()) as u64);
}

#[test]
fn catalog_generation_reuses_content_but_adoption_always_revalidates_it() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("resource.txt");
    fs::write(&file, "abc").unwrap();
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let first = measure_inner(folder.path(), true).unwrap();
    assert_eq!(measure_inner(folder.path(), true).unwrap(), first);
    fs::write(&file, "xyz").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_ne!(measure_inner(folder.path(), false).unwrap().0, first.0);
    fs::write(&file, "a longer resource").unwrap();
    let changed = measure_inner(folder.path(), true).unwrap();
    assert_ne!(changed, first);
    fs::rename(&file, folder.path().join("renamed.txt")).unwrap();
    let renamed = measure_inner(folder.path(), true).unwrap();
    assert_ne!(renamed.0, changed.0);
    assert_eq!(renamed, measure_inner(folder.path(), false).unwrap());
}
