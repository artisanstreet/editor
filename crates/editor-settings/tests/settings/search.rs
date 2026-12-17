use editor_core::{SettingsPage, SettingsSection};
use editor_settings::search::{Body, Content, Detail, Hit, Page, Row, Section, search};

const SKILLS: SettingsPage = SettingsPage::Section(SettingsSection::Skills);
const CODEX: SettingsPage = SettingsPage::Engine(artisan_api::EngineId::Codex);

fn toggle(name: &str, description: &str) -> Row<&'static str> {
    Row::described(name, "", description, Detail::WhenMatched, Some("switch"))
}

fn pages() -> Vec<Page<&'static str>> {
    vec![
        Page {
            target: SettingsPage::General,
            keywords: "",
            sections: vec![Section::rows(
                "Performance",
                vec![
                    Row::setting("Refresh rate", "fps monitor", "rates"),
                    Row::setting("V-Sync", "vsync", "switch"),
                ],
            )],
        },
        Page {
            target: SettingsPage::Threads,
            keywords: "",
            sections: vec![Section::rows(
                "Assistance",
                vec![
                    toggle("Suggest next message", "The composer offers a reply."),
                    toggle("Summary titles", "A thread takes its engine's title."),
                ],
            )],
        },
        Page {
            target: CODEX,
            keywords: "engine harness codex openai",
            sections: vec![
                Section::rows(
                    "Behaviour",
                    vec![toggle("Code mode", ""), toggle("Background compaction", "")],
                )
                .action(Some("add")),
            ],
        },
        Page {
            target: SettingsPage::Hosts,
            keywords: "machines",
            sections: vec![
                Section::whole("Artisan Datagram Relay", "adr", "relay"),
                Section::rows(
                    "Computers",
                    vec![
                        Row::custom("Studio", "", vec!["studio"]),
                        Row::custom("Laptop", "", vec!["laptop"]),
                    ],
                ),
            ],
        },
        Page {
            target: SKILLS,
            keywords: "",
            sections: vec![Section::rows(
                "Skills",
                vec![
                    Row::setting("docs", "", "docs"),
                    Row::Accompanying("failure"),
                ],
            )],
        },
    ]
}

fn names(hit: &Hit<&'static str>) -> Vec<String> {
    match &hit.section.body {
        Body::Whole(content) | Body::Editing(content) => vec![(*content).to_owned()],
        Body::Rows(rows) => rows
            .iter()
            .map(|row| match row {
                Row::Accompanying(content) => (*content).to_owned(),
                Row::Found { terms, .. } => terms.name.clone(),
            })
            .collect(),
    }
}

fn found(query: &str) -> Vec<(SettingsPage, Vec<String>)> {
    search(query, pages())
        .iter()
        .map(|hit| (hit.page, names(hit)))
        .collect()
}

fn rows(page: SettingsPage, names: &[&str]) -> (SettingsPage, Vec<String>) {
    (page, names.iter().map(|name| (*name).to_owned()).collect())
}

#[test]
fn a_page_name_brings_its_whole_page_with_its_namesake_first_and_hides_description_matches() {
    assert_eq!(
        found("comp"),
        [
            rows(SettingsPage::Hosts, &["Studio", "Laptop"]),
            rows(SettingsPage::Hosts, &["relay"]),
            rows(CODEX, &["Background compaction"]),
        ]
    );
}

#[test]
fn descriptions_are_found_by_longer_words_when_nothing_is_named_so() {
    let hits = search("composer", pages());
    assert_eq!(hits.len(), 1);
    assert_eq!(names(&hits[0]), ["Suggest next message"]);
    assert!(hits[0].described, "the description explains the match");
    assert!(found("rep").is_empty());
}

#[test]
fn every_word_has_to_match_and_may_name_the_page_the_section_or_the_setting() {
    assert_eq!(
        found("codex compaction"),
        [rows(CODEX, &["Background compaction"])]
    );
    assert_eq!(
        found("Codex BEHAVIOUR"),
        [rows(CODEX, &["Code mode", "Background compaction"])]
    );
    assert!(found("codex refresh").is_empty());
}

#[test]
fn words_match_from_their_start_and_through_punctuation() {
    assert_eq!(found("v-sync"), [rows(SettingsPage::General, &["V-Sync"])]);
    assert_eq!(found("vsync"), [rows(SettingsPage::General, &["V-Sync"])]);
    assert_eq!(
        found("fps"),
        [rows(SettingsPage::General, &["Refresh rate"])]
    );
    assert!(found("action").is_empty());
    assert!(found(" – ").is_empty());
}

#[test]
fn a_failure_stays_beside_the_setting_it_belongs_to() {
    assert_eq!(found("docs"), [rows(SKILLS, &["docs", "failure"])]);
    assert!(found("failure").is_empty());
}

#[test]
fn an_open_form_stays_in_the_results_whatever_the_query_matches() {
    let mut pages = pages();
    pages.push(Page {
        target: SettingsPage::Account,
        keywords: "",
        sections: vec![Section::new(
            Some("Phone number"),
            "",
            Body::Editing("form"),
        )],
    });
    let hits = search("fps", pages);
    assert_eq!(names(&hits[0]), ["form"]);
    assert_eq!(names(&hits[1]), ["Refresh rate"]);
}

#[test]
fn settings_keep_their_controls_and_lose_the_section_action_when_filtered() {
    let hits = search("compaction", pages());
    assert_eq!(hits[0].section.action, None);
    let Body::Rows(rows) = &hits[0].section.body else {
        panic!("a filtered section lists rows");
    };
    assert!(matches!(
        rows[0],
        Row::Found {
            content: Content::Setting {
                control: Some("switch"),
                ..
            },
            ..
        }
    ));
    assert_eq!(search("codex", pages())[0].section.action, Some("add"));
}
