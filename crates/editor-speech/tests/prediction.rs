use editor_speech::{Confidence, Country, Evidence, Language, Source, predict};

fn country(code: &str) -> Country {
    Country::from_alpha2(code).expect("test country codes are valid")
}

fn writing(language: Language, share: f64, samples: u16) -> Evidence {
    Evidence::Writing {
        language,
        share,
        samples,
    }
}

#[test]
fn norwegian_developer_with_english_interface_speaks_norwegian() {
    let prediction = predict(&[
        Evidence::SystemLanguage {
            language: Language::English,
            rank: 0,
        },
        Evidence::SystemLanguage {
            language: Language::Norwegian,
            rank: 1,
        },
        Evidence::RegionalFormat(Language::Norwegian),
        Evidence::Keyboard {
            language: Language::Norwegian,
            rank: 0,
        },
        Evidence::Location(country("NO")),
        writing(Language::English, 1.0, 40),
    ])
    .expect("evidence yields a prediction");
    assert_eq!(prediction.tongue, Language::Norwegian);
    assert_eq!(prediction.confidence, Confidence::Strong);
    assert!(prediction.sources.contains(&Source::Keyboard));
    assert!(prediction.sources.contains(&Source::Location));
}

#[test]
fn american_with_english_everything_speaks_english() {
    let prediction = predict(&[
        Evidence::SystemLanguage {
            language: Language::English,
            rank: 0,
        },
        Evidence::Keyboard {
            language: Language::English,
            rank: 0,
        },
        Evidence::Location(country("US")),
        writing(Language::English, 1.0, 25),
    ])
    .expect("evidence yields a prediction");
    assert_eq!(prediction.tongue, Language::English);
    assert_eq!(prediction.confidence, Confidence::Strong);
}

fn all_english_setup(location: Option<&str>) -> Vec<Evidence> {
    let mut evidence = vec![
        Evidence::SystemLanguage {
            language: Language::English,
            rank: 0,
        },
        Evidence::RegionalFormat(Language::English),
        Evidence::Keyboard {
            language: Language::English,
            rank: 0,
        },
        writing(Language::English, 1.0, 30),
    ];
    evidence.extend(location.map(|code| Evidence::Location(country(code))));
    evidence
}

#[test]
fn an_all_english_computer_in_norway_speaks_norwegian() {
    let prediction = predict(&all_english_setup(Some("NO"))).expect("evidence yields a prediction");
    assert_eq!(prediction.tongue, Language::Norwegian);
    assert_eq!(prediction.sources, vec![Source::Location]);
    assert_eq!(prediction.ranking[1].0, Language::English);
}

#[test]
fn an_all_english_computer_in_an_english_country_speaks_english() {
    for code in ["GB", "US", "AU"] {
        let prediction =
            predict(&all_english_setup(Some(code))).expect("evidence yields a prediction");
        assert_eq!(prediction.tongue, Language::English, "{code}");
    }
}

#[test]
fn an_all_english_computer_with_no_location_speaks_english() {
    let prediction = predict(&all_english_setup(None)).expect("evidence yields a prediction");
    assert_eq!(prediction.tongue, Language::English);
}

#[test]
fn keyboard_picks_the_language_inside_a_multilingual_country() {
    let location_only =
        predict(&[Evidence::Location(country("CH"))]).expect("a known country yields a prediction");
    assert_eq!(location_only.tongue, Language::German);
    assert_ne!(location_only.confidence, Confidence::Strong);

    let with_keyboard = predict(&[
        Evidence::Location(country("CH")),
        Evidence::Keyboard {
            language: Language::French,
            rank: 0,
        },
    ])
    .expect("evidence yields a prediction");
    assert_eq!(with_keyboard.tongue, Language::French);
}

#[test]
fn a_non_english_interface_outweighs_english_writing() {
    let prediction = predict(&[
        Evidence::SystemLanguage {
            language: Language::German,
            rank: 0,
        },
        writing(Language::English, 1.0, 50),
    ])
    .expect("evidence yields a prediction");
    assert_eq!(prediction.tongue, Language::German);
}

#[test]
fn writing_alone_decides_when_nothing_else_is_known() {
    let prediction = predict(&[
        writing(Language::Spanish, 0.8, 20),
        writing(Language::English, 0.2, 20),
    ])
    .expect("evidence yields a prediction");
    assert_eq!(prediction.tongue, Language::Spanish);
    assert_eq!(prediction.sources, vec![Source::Writing]);
}

#[test]
fn no_evidence_predicts_nothing() {
    assert_eq!(predict(&[]), None);
    assert_eq!(predict(&[Evidence::Location(country("AQ"))]), None);
}

#[test]
fn ranking_shares_sum_to_one() {
    let prediction = predict(&[
        Evidence::Location(country("BE")),
        Evidence::SystemLanguage {
            language: Language::English,
            rank: 0,
        },
    ])
    .expect("evidence yields a prediction");
    let total: f64 = prediction.ranking.iter().map(|(_, share)| share).sum();
    assert!((total - 1.0).abs() < 1e-9, "shares sum to {total}");
    assert_eq!(prediction.tongue, Language::Dutch);
}

#[test]
fn a_country_without_language_data_counts_as_no_location() {
    let mut unknown = all_english_setup(Some("AQ"));
    unknown.push(writing(Language::Norwegian, 0.3, 30));
    let mut unplaced = all_english_setup(None);
    unplaced.push(writing(Language::Norwegian, 0.3, 30));
    assert_eq!(predict(&unknown), predict(&unplaced));
}

#[test]
fn a_german_interface_in_britain_speaks_german() {
    let prediction = predict(&[
        Evidence::SystemLanguage {
            language: Language::German,
            rank: 0,
        },
        Evidence::Location(country("GB")),
        writing(Language::English, 1.0, 30),
    ])
    .expect("evidence yields a prediction");
    assert_eq!(prediction.tongue, Language::German);
}

#[test]
fn a_second_keyboard_gives_away_an_english_machine_with_no_location() {
    let mut evidence = all_english_setup(None);
    evidence.retain(|item| !matches!(item, Evidence::Writing { .. }));
    evidence.push(Evidence::Keyboard {
        language: Language::Norwegian,
        rank: 1,
    });
    let prediction = predict(&evidence).expect("evidence yields a prediction");
    assert_eq!(prediction.tongue, Language::Norwegian);
}

#[test]
fn outside_english_speaking_countries_a_lone_foreign_language_on_the_machine_wins() {
    let clues = [
        Evidence::SystemLanguage {
            language: Language::Japanese,
            rank: 1,
        },
        Evidence::RegionalFormat(Language::Japanese),
        Evidence::Keyboard {
            language: Language::Japanese,
            rank: 1,
        },
        writing(Language::Japanese, 0.3, 30),
        writing(Language::Japanese, 1.0, 3),
    ];
    for code in ["NO", "DE", "BR", "CH", "BE", "IN", "HK"] {
        for clue in clues {
            let mut evidence = all_english_setup(Some(code));
            evidence.push(clue);
            let prediction = predict(&evidence).expect("evidence yields a prediction");
            assert_eq!(
                prediction.tongue,
                Language::Japanese,
                "{code} with {clue:?}: {:?}",
                prediction.ranking
            );
        }
    }
}
