use artisan_api::ProjectId;
use editor_core::HostId;
use editor_sidebar::grouping::{Member, groups};
use std::collections::{BTreeMap, BTreeSet};

fn member(host: &str, path: &str, name: &str, repository: Option<&str>) -> Member {
    Member {
        host: HostId(host.to_owned()),
        project: ProjectId(format!("{host}:{path}")),
        name: name.to_owned(),
        path: path.to_owned(),
        repository: repository.map(str::to_owned),
    }
}

fn shown(members: &[Member]) -> BTreeSet<(String, Vec<String>)> {
    let mut found: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for ((_, project), group) in groups(members.to_vec()) {
        found
            .entry(group.key.to_string())
            .or_insert_with(|| (group.label, Vec::new()))
            .1
            .push(project.0);
    }
    found
        .into_values()
        .map(|(label, mut projects)| {
            projects.sort();
            (label, projects)
        })
        .collect()
}

fn expect(case: &str, members: &[Member], expected: &[(&str, &[&str])]) {
    let expected: BTreeSet<_> = expected
        .iter()
        .map(|(label, projects)| {
            (
                (*label).to_owned(),
                projects.iter().map(|id| (*id).to_owned()).collect(),
            )
        })
        .collect();
    assert_eq!(shown(members), expected, "{case}");
    let reversed: Vec<_> = members.iter().rev().cloned().collect();
    assert_eq!(shown(&reversed), expected, "{case}, whatever comes first");
}

#[test]
fn projects_merge_unless_a_fact_tells_them_apart() {
    expect(
        "the same plain folder on two computers",
        &[
            member(
                "desk",
                "/home/s/projects/artisanstreet",
                "artisanstreet",
                None,
            ),
            member("mini", "/Users/s/code/artisanstreet", "Artisanstreet", None),
        ],
        &[(
            "artisanstreet",
            &[
                "desk:/home/s/projects/artisanstreet",
                "mini:/Users/s/code/artisanstreet",
            ],
        )],
    );
    expect(
        "one remote written in different ways, under different folder names",
        &[
            member(
                "desk",
                "/a/editor",
                "editor",
                Some("https://github.com/Artisan/Editor.git"),
            ),
            member(
                "desk",
                "/a/editor-fix",
                "editor-fix",
                Some("https://github.com/artisan/editor"),
            ),
            member(
                "mini",
                "/b/ed",
                "ed",
                Some("https://github.com/artisan/editor/"),
            ),
        ],
        &[(
            "artisan/editor",
            &["desk:/a/editor", "desk:/a/editor-fix", "mini:/b/ed"],
        )],
    );
    expect(
        "a folder without a remote joins the repository it is named after",
        &[
            member(
                "desk",
                "/a/ed",
                "ed",
                Some("https://github.com/artisan/editor"),
            ),
            member("mini", "/b/editor", "editor", None),
        ],
        &[("artisan/editor", &["desk:/a/ed", "mini:/b/editor"])],
    );
    expect(
        "one folder added twice",
        &[
            member("desk", "/a/varde", "varde", None),
            Member {
                project: ProjectId("again".to_owned()),
                ..member("desk", "/a/varde/", "varde", None)
            },
        ],
        &[("varde", &["again", "desk:/a/varde"])],
    );
}

#[test]
fn different_remotes_and_different_folders_on_one_computer_stay_apart() {
    expect(
        "two remotes sharing a name",
        &[
            member(
                "desk",
                "/a/web",
                "web",
                Some("https://github.com/artisan/web"),
            ),
            member(
                "mini",
                "/b/web",
                "web",
                Some("https://github.com/varde/web"),
            ),
        ],
        &[
            ("artisan/web", &["desk:/a/web"]),
            ("varde/web", &["mini:/b/web"]),
        ],
    );
    expect(
        "one owner and name on two services",
        &[
            member(
                "desk",
                "/a/web",
                "web",
                Some("https://github.com/artisan/web"),
            ),
            member(
                "mini",
                "/b/web",
                "web",
                Some("https://gitlab.com/artisan/web"),
            ),
        ],
        &[
            ("github.com/artisan/web", &["desk:/a/web"]),
            ("gitlab.com/artisan/web", &["mini:/b/web"]),
        ],
    );
    expect(
        "two folders on one computer",
        &[
            member("desk", "/work/api", "api", None),
            member("desk", "/home/api", "api", None),
        ],
        &[
            ("home/api", &["desk:/home/api"]),
            ("work/api", &["desk:/work/api"]),
        ],
    );
    expect(
        "a plain copy beside its repository",
        &[
            member(
                "desk",
                "/a/editor",
                "editor",
                Some("https://github.com/artisan/editor"),
            ),
            member("desk", "/backup/editor", "editor", None),
        ],
        &[
            ("artisan/editor", &["desk:/a/editor"]),
            ("editor", &["desk:/backup/editor"]),
        ],
    );
}
