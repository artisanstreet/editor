use super::*;
use std::os::unix::fs::PermissionsExt as _;

fn file(text: &str) -> PortableFile {
    PortableFile {
        content: BASE64.encode(text),
        executable: false,
    }
}

#[test]
fn a_skill_keeps_its_files_and_runnable_scripts_on_another_computer() {
    let first = tempfile::tempdir().unwrap();
    let skill = first.path().join("deploy");
    fs::create_dir_all(skill.join("scripts")).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: deploy\ndescription: Ship\n---\n",
    )
    .unwrap();
    let script = skill.join("scripts/run.sh");
    fs::write(&script, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let mut packed = pack_skills(first.path()).unwrap().0;
    let portable = packed.remove("deploy").unwrap().unwrap();
    let payload = serde_json::Value::from(portable.clone());
    assert_eq!(payload, serde_json::to_value(&portable).unwrap());
    let received: PortableSkill = serde_json::from_value(payload).unwrap();
    let second = tempfile::tempdir().unwrap();
    received
        .unpack("deploy", &second.path().join("deploy"))
        .unwrap();
    let mut copied = pack_skills(second.path()).unwrap().0;
    assert_eq!(copied.remove("deploy").unwrap().unwrap(), portable);
    let mode = fs::metadata(second.path().join("deploy/scripts/run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111);
}

#[test]
fn packing_rejects_a_renamed_skill_even_with_a_matching_nested_file() {
    let source = tempfile::tempdir().unwrap();
    let skill = source.path().join("deploy");
    fs::create_dir_all(skill.join("examples")).unwrap();
    fs::write(skill.join("SKILL.md"), "---\nname: publish\n---\n").unwrap();
    fs::write(skill.join("examples/SKILL.md"), "---\nname: deploy\n---\n").unwrap();
    let mut packed = pack_skills(source.path()).unwrap().0;
    assert!(matches!(
        packed.remove("deploy").unwrap(),
        Err(PackSkillError::Renamed { folder }) if folder == "deploy"
    ));
}

#[test]
fn a_shared_skill_cannot_write_outside_its_folder_or_pose_as_another() {
    let target = tempfile::tempdir().unwrap();
    let folder = target.path().join("deploy");
    let header = "---\nname: deploy\ndescription: Ship\n---\n";
    for path in [
        "../escaped",
        "/tmp/escaped",
        "a/../../escaped",
        "a\\..\\escaped",
    ] {
        let skill = PortableSkill(BTreeMap::from([
            ("SKILL.md".into(), file(header)),
            (path.into(), file("x")),
        ]));
        assert!(matches!(
            skill.unpack("deploy", &folder),
            Err(UnpackSkillError::UnsafePath { .. })
        ));
    }
    assert!(!target.path().join("escaped").exists());
    let posing = PortableSkill(BTreeMap::from([("SKILL.md".into(), file(header))]));
    assert!(matches!(
        posing.unpack("review", &folder),
        Err(UnpackSkillError::Renamed { .. })
    ));
}
