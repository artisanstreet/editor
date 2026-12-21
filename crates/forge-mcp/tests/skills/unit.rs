use artisan_api::Listing;

fn listing(publisher: &str, name: &str, installs: u64) -> Listing {
    Listing {
        id: format!("skills.sh:{publisher}/{name}"),
        name: name.to_owned(),
        publisher: publisher.to_owned(),
        source: "skills.sh".to_owned(),
        installs,
    }
}

#[test]
fn skills_published_under_one_name_are_listed_once_by_their_most_installed_publisher() {
    let output = super::listings(&[
        listing("small/tools", "pdf", 40),
        listing("acme/skills", "pdf", 12_500),
        listing("tiny/kit", "pdf", 1),
        listing("acme/skills", "review", 1),
    ]);
    assert_eq!(
        output,
        "- **pdf** by acme/skills, 12500 installs, 2 other publishers `skills.sh:acme/skills/pdf`\n\
         - **review** by acme/skills, 1 install `skills.sh:acme/skills/review`"
    );
}
