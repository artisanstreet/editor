use editor_speech::{Evidence, Language, writing};

fn shares(evidence: &[Evidence]) -> Vec<(Language, f64)> {
    evidence
        .iter()
        .map(|item| match item {
            Evidence::Writing {
                language, share, ..
            } => (*language, *share),
            other @ (Evidence::SystemLanguage { .. }
            | Evidence::RegionalFormat(_)
            | Evidence::Keyboard { .. }
            | Evidence::Location(_)) => {
                panic!("writing produced non-writing evidence: {other:?}")
            }
        })
        .collect()
}

#[test]
fn norwegian_titles_are_recognised_with_a_norwegian_hint() {
    let titles = [
        "Fiks krasj når tråden lastes inn på nytt",
        "Legg til innstillinger for tale og språk",
        "Hvorfor henger byggingen etter oppdatering",
        "Rydd opp i gamle grener og lukk pull requests",
        "Fix the scroll lag in long threads",
    ];
    let evidence = writing::evidence(titles, &[Language::Norwegian]);
    let shares = shares(&evidence);
    let top = shares
        .iter()
        .max_by(|left, right| left.1.total_cmp(&right.1))
        .expect("titles yield writing evidence");
    assert_eq!(top.0, Language::Norwegian);
    assert!(
        shares
            .iter()
            .any(|(language, _)| *language == Language::English)
    );
}

#[test]
fn short_titles_carry_no_evidence() {
    let evidence = writing::evidence(["Fix it", "ok", "Hei"], &[Language::Norwegian]);
    assert_eq!(evidence, Vec::<Evidence>::new());
}

#[test]
fn samples_count_every_recognised_title() {
    let titles = [
        "Warum stürzt der Editor beim Start ab",
        "Bitte die Einstellungen für Sprache prüfen",
        "Der Build hängt nach dem Update",
    ];
    let evidence = writing::evidence(titles, &[]);
    assert!(matches!(
        evidence.as_slice(),
        [Evidence::Writing {
            language: Language::German,
            samples: 3,
            ..
        }]
    ));
}
