use super::*;
use artisan_api::{PlanStep, StepStatus, TextContent};
fn database() -> Connection {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::schema::migrate(
        &mut conn,
        &crate::schema::Upgrade::of(&crate::Environment::system()),
    )
    .unwrap();
    conn
}
fn steps(count: usize) -> Vec<PlanStep> {
    (0..count)
        .map(|index| PlanStep {
            text: format!("Step {index}: αβ🙂").into(),
            status: StepStatus::Pending,
        })
        .collect()
}
#[test]
fn five_thousand_records_use_indexed_bounded_ranges_and_keep_order() {
    let conn = database();
    let original = steps(5000);
    let reference = store(&stamped(&conn), &original, &BTreeSet::new(), 0, 0).unwrap();
    assert_eq!(reference.count, 5000);
    assert!(serde_json::to_string(&reference).unwrap().len() < 256);
    let duplicate = store(&stamped(&conn), &original, &BTreeSet::new(), 0, 0).unwrap();
    assert_eq!(reference, duplicate);
    assert_eq!(
        conn.query_row(include_str!("content_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row(include_str!("record_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        5000
    );
    let mut actual = Vec::new();
    let mut offset = 0;
    while offset < reference.count {
        let page = range::<PlanStep>(
            &conn,
            &reference.source.id,
            CollectionQuery {
                offset,
                limit: None,
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(page.start, offset);
        assert_eq!(page.end - offset, page.records.len() as u64);
        assert!(page.records.len() <= 64);
        offset = page.end;
        actual.extend(page.records);
    }
    assert_eq!(actual, original);
    let last = range::<PlanStep>(
        &conn,
        &reference.source.id,
        CollectionQuery {
            offset: 4999,
            limit: Some(1),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(last.records, original[4999..]);
    range::<PlanStep>(
        &conn,
        &reference.source.id,
        CollectionQuery {
            offset: 5001,
            limit: None,
        },
    )
    .expect_err("an offset past the end is refused");
    range::<PlanStep>(
        &conn,
        &reference.source.id,
        CollectionQuery {
            offset: 0,
            limit: Some(65),
        },
    )
    .expect_err("a limit over the range cap is refused");
    let saved = artisan_api::Collection::Stored(reference);
    assert_eq!(resolve::<PlanStep>(&conn, &saved).unwrap(), original);
}
#[test]
fn a_reader_finishes_a_saved_plan_if_cleanup_runs_between_pages() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("collection.sqlite3");
    let mut reader = Connection::open(&path).unwrap();
    reader.pragma_update(None, "journal_mode", "WAL").unwrap();
    crate::schema::migrate(
        &mut reader,
        &crate::schema::Upgrade::of(&crate::Environment::system()),
    )
    .unwrap();
    let writer = Connection::open(&path).unwrap();
    let original = steps(150);
    let reference = store(&stamped(&reader), &original, &BTreeSet::new(), 0, 0).unwrap();
    let saved = artisan_api::Collection::Stored(reference);
    let mut seen = Vec::new();
    visit_until(&reader, &saved, |record: &PlanStep| {
        if seen.is_empty() {
            assert_eq!(crate::content::collect(&writer, i64::MAX).unwrap(), 1);
        }
        seen.push(record.clone());
        Ok(ControlFlow::Continue(()))
    })
    .unwrap();
    assert_eq!(seen, original);
    assert!(matches!(
        resolve(&reader, &saved),
        Err(ContentError::Missing { .. })
    ));
}

#[test]
fn collection_metrics_check_the_source_and_any_supplied_record_count() {
    let conn = database();
    let mut reference = store(&stamped(&conn), &steps(2), &BTreeSet::new(), 17, 23).unwrap();
    let source = &reference.source;
    let totals = source_metrics(&conn, source).unwrap();
    assert_eq!(totals.authored, 17);
    assert_eq!(totals.structural, source.bytes + 23);

    reference.count += 1;
    assert!(matches!(
        metrics(&conn, &reference),
        Err(ContentError::UnknownReference { content }) if content == source.id
    ));
    for changed in [
        ContentRef {
            bytes: source.bytes + 1,
            ..source.clone()
        },
        ContentRef {
            lines: source.lines + 1,
            ..source.clone()
        },
    ] {
        assert!(matches!(
            source_metrics(&conn, &changed),
            Err(ContentError::UnknownReference { content }) if content == source.id
        ));
    }
}

#[test]
fn shared_question_options_still_check_every_reference() {
    let conn = database();
    let options = [artisan_api::QuestionOption {
        id: "choice".into(),
        label: "One".into(),
        description: None,
    }];
    let reference = store(&stamped(&conn), &options, &BTreeSet::new(), 0, 0).unwrap();
    let question = |id: &str, options| artisan_api::Question {
        id: id.into(),
        header: None,
        text: "Pick".into(),
        multi_select: false,
        options: artisan_api::Collection::Stored(options),
    };
    let normalize = |second| {
        normalize_item(
            &stamped(&conn),
            &mut artisan_api::ItemKind::Question {
                questions: vec![
                    question("first", reference.clone()),
                    question("second", second),
                ]
                .into(),
                answers: None,
                answer_text: None,
                blocking: false,
            },
        )
    };
    normalize(reference.clone()).unwrap();
    let mut count = reference.clone();
    count.count += 1;
    let mut bytes = reference.clone();
    bytes.source.bytes += 1;
    let mut lines = reference.clone();
    lines.source.lines += 1;
    for changed in [count, bytes, lines] {
        assert!(
            matches!(normalize(changed),Err(ContentError::UnknownReference{content}) if content == reference.source.id)
        );
    }
}

#[test]
fn missing_collection_sources_take_precedence_over_malformed_source_ids() {
    let conn = database();
    let mut reference = forge_content::collection_ref(&steps(2)).unwrap();
    reference.source.id = ContentId("malformed".into());
    let source = &reference.source;
    assert!(matches!(
        source_metrics(&conn, source),
        Err(ContentError::Missing { content }) if content == source.id
    ));
    assert!(matches!(
        metrics(&conn, &reference),
        Err(ContentError::InvalidIdentity { content }) if content == source.id
    ));

    conn.execute(
        INSERT_COLLECTION,
        params![source.id.as_str(), reference.count, 0, 0],
    )
    .unwrap();
    assert!(matches!(
        source_metrics(&conn, source),
        Err(ContentError::InvalidIdentity { content }) if content == source.id
    ));
}

#[test]
fn a_full_page_of_unicode_records_excludes_separators_from_its_byte_budget() {
    let conn = database();
    let mut records = steps(6);
    for (record, bytes) in records
        .iter_mut()
        .zip([190, 32767, 32768, 32768, 32769, 100])
    {
        let padding = bytes - encode(record).unwrap().len();
        let TextContent::Inline(text) = &mut record.text else {
            panic!("the fixture starts with inline steps")
        };
        text.push_str(&"x".repeat(padding));
    }
    let reference = store(&stamped(&conn), &records, &BTreeSet::new(), 0, 0).unwrap();
    let page = |offset| {
        range::<PlanStep>(
            &conn,
            &reference.source.id,
            CollectionQuery {
                offset,
                limit: None,
            },
        )
        .unwrap()
        .unwrap()
    };
    let first = page(1);
    assert_eq!(first.records, records[1..5]);
    assert_eq!(page(first.end).records, records[5..]);
}

#[test]
fn byte_budget_bounds_a_page_even_when_count_limit_is_not_reached() {
    let conn = database();
    let original: Vec<_> = (0..4000)
        .map(|index| PlanStep {
            text: format!("{index}{}", "α".repeat(6000)).into(),
            status: StepStatus::Pending,
        })
        .collect();
    let reference = store(&stamped(&conn), &original, &BTreeSet::new(), 0, 0).unwrap();
    let page = range::<PlanStep>(&conn, &reference.source.id, CollectionQuery::default())
        .unwrap()
        .unwrap();
    assert!(page.records.len() < 64);
    assert_eq!(page.records, original[..page.records.len()]);
    let encoded: usize = page
        .records
        .iter()
        .map(|record| serde_json::to_string(record).unwrap().len())
        .sum();
    assert!(encoded <= artisan_api::COLLECTION_RANGE_BYTES);
}
#[test]
fn a_collection_reports_its_first_invalid_dependency_before_saving_records() {
    let conn = database();
    let records = steps(3);
    let parent = forge_content::collection_ref(&records).unwrap().source.id;
    let earlier = ContentId("0".repeat(64));
    let later = ContentId("f".repeat(64));
    let mut dependencies = BTreeSet::from([later, parent.clone(), earlier.clone()]);
    assert!(matches!(
        store(&stamped(&conn), &records, &dependencies, 0, 0),
        Err(ContentError::MissingDependency { content }) if content == earlier
    ));
    dependencies.remove(&earlier);
    assert!(matches!(
        store(&stamped(&conn), &records, &dependencies, 0, 0),
        Err(ContentError::SelfDependency { content }) if content == parent
    ));
    assert_eq!(
        conn.query_row(include_str!("record_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn nested_sources_survive_item_updates_then_collect_after_parent_grace() {
    let conn = database();
    let mut text = TextContent::Inline("a large step\n".repeat(3000));
    crate::content::normalize_text(&stamped(&conn), &mut text).unwrap();
    let TextContent::Stored(child_source) = &text else {
        panic!("large text must be stored")
    };
    let child_bytes = child_source.bytes;
    let child = child_source.id.clone();
    let dependencies = BTreeSet::from([child]);
    let parent = store(
        &stamped(&conn),
        &[PlanStep {
            text,
            status: StepStatus::Pending,
        }],
        &dependencies,
        child_bytes,
        0,
    )
    .unwrap();
    conn.execute(
        include_str!("own_by_owner.sql"),
        [parent.source.id.as_str()],
    )
    .unwrap();
    assert_eq!(crate::content::collect(&conn, i64::MAX).unwrap(), 0);
    conn.execute(include_str!("disown_owner.sql"), []).unwrap();
    assert_eq!(
        crate::content::collect(&conn, artisan_api::now()).unwrap(),
        0
    );
    assert_eq!(crate::content::collect(&conn, i64::MAX).unwrap(), 1);
    assert_eq!(
        crate::content::collect(&conn, artisan_api::now()).unwrap(),
        0
    );
    assert_eq!(crate::content::collect(&conn, i64::MAX).unwrap(), 1);
    assert_eq!(
        conn.query_row(include_str!("record_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
}
#[test]
fn rollback_and_missing_index_cannot_publish_partial_collections() {
    let mut conn = database();
    {
        let tx = conn.transaction().unwrap();
        store(&stamped(&tx), &steps(5000), &BTreeSet::new(), 0, 0).unwrap();
    }
    assert_eq!(
        conn.query_row(include_str!("content_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        conn.query_row(include_str!("record_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
    let reference = store(&stamped(&conn), &steps(5000), &BTreeSet::new(), 0, 0).unwrap();
    conn.execute(
        include_str!("drop_record_4000.sql"),
        [reference.source.id.as_str()],
    )
    .unwrap();
    range::<PlanStep>(
        &conn,
        &reference.source.id,
        CollectionQuery {
            offset: 3999,
            limit: Some(4),
        },
    )
    .expect_err("a range over a missing record is refused");
    let saved = artisan_api::Collection::Stored(reference);
    resolve::<PlanStep>(&conn, &saved).expect_err("a handoff cannot omit a missing step");
}
#[test]
fn selected_labels_follow_answer_order_across_pages_and_number_unselected_duplicates() {
    let conn = database();
    let options = (0..150)
        .map(|i| artisan_api::QuestionOption {
            id: i.to_string(),
            label: if i == 1 || i == 149 {
                "Same".into()
            } else {
                format!("Choice {i}")
            },
            description: None,
        })
        .collect::<Vec<_>>();
    let reference = store(&stamped(&conn), &options, &BTreeSet::new(), 0, 0).unwrap();
    let question = artisan_api::Question {
        id: "q".into(),
        header: None,
        text: "Pick".into(),
        multi_select: true,
        options: artisan_api::Collection::Stored(reference),
    };
    let selected = |first| artisan_api::QuestionAnswer::Choices {
        ids: (1..=first)
            .rev()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .into(),
    };
    let mut expected: Vec<_> = (2..=128).rev().map(|i| format!("Choice {i}")).collect();
    expected.push("Same (option 2 of 150)".into());
    assert_eq!(
        answer_text(&conn, &question, &selected(128)).unwrap(),
        expected.join(", ")
    );
    assert!(matches!(
        answer_text(&conn, &question, &selected(150)),
        Err(ContentError::Refused(AnswerRefused::UnknownChoice))
    ));
}

#[test]
fn selected_option_lookup_uses_opaque_keys_and_preserves_duplicate_labels() {
    let conn = database();
    let options = (0..5000)
        .map(|index| artisan_api::QuestionOption {
            id: format!("opaque-{index}"),
            label: "Same".into(),
            description: None,
        })
        .collect::<Vec<_>>();
    let reference = store(&stamped(&conn), &options, &BTreeSet::new(), 0, 0).unwrap();
    let question = artisan_api::Question {
        id: "question".into(),
        header: None,
        text: "Pick".into(),
        multi_select: false,
        options: artisan_api::Collection::Stored(reference),
    };
    let answer = artisan_api::QuestionAnswer::Choices {
        ids: vec!["opaque-4999".into()].into(),
    };
    validate_answer(&conn, &question, Some(&answer)).unwrap();
    assert_eq!(
        answer_text(&conn, &question, &answer).unwrap(),
        "Same (option 5000 of 5000)"
    );
    validate_answer(
        &conn,
        &question,
        Some(&artisan_api::QuestionAnswer::Choices {
            ids: vec!["Same".into()].into(),
        }),
    )
    .expect_err("a choice label is not a choice id");
    validate_answer(
        &conn,
        &question,
        Some(&artisan_api::QuestionAnswer::Choices {
            ids: vec!["opaque-1".into(), "opaque-1".into()].into(),
        }),
    )
    .expect_err("the same choice twice is refused");
}
#[test]
fn saved_options_check_opaque_keys_even_at_the_end_of_a_long_selection() {
    let conn = database();
    let options = (0..130)
        .map(|index| artisan_api::QuestionOption {
            id: format!("雪\n\"{index}\0id"),
            label: format!("Choice {index}"),
            description: None,
        })
        .collect::<Vec<_>>();
    let reference = store(&stamped(&conn), &options, &BTreeSet::new(), 0, 0).unwrap();
    let question = artisan_api::Question {
        id: "many".into(),
        header: None,
        text: "Pick".into(),
        multi_select: true,
        options: artisan_api::Collection::Stored(reference),
    };
    let mut ids: Vec<_> = options
        .iter()
        .rev()
        .skip(1)
        .map(|option| option.id.clone())
        .collect();
    let answer = |ids: Vec<String>| artisan_api::QuestionAnswer::Choices { ids: ids.into() };
    validate_answer(&conn, &question, Some(&answer(ids.clone()))).unwrap();
    ids[128].push('x');
    assert!(matches!(
        validate_answer(&conn, &question, Some(&answer(ids))),
        Err(ContentError::Refused(AnswerRefused::UnknownChoice))
    ));
}

#[test]
fn five_thousand_saved_answer_records_and_choice_ids_keep_nested_ownership() {
    let conn = database();
    let mut kind = artisan_api::ItemKind::Question {
        blocking: false,
        answer_text: None,
        questions: vec![artisan_api::Question {
            id: "q".into(),
            header: None,
            text: "Choose".into(),
            multi_select: true,
            options: vec![].into(),
        }]
        .into(),
        answers: Some(
            vec![Some(artisan_api::QuestionAnswer::Choices {
                ids: (0..5000)
                    .map(|index| format!("id-{index}"))
                    .collect::<Vec<_>>()
                    .into(),
            })]
            .into(),
        ),
    };
    normalize_item(&stamped(&conn), &mut kind).unwrap();
    let artisan_api::ItemKind::Question {
        answers: Some(artisan_api::Collection::Inline(answers)),
        ..
    } = &kind
    else {
        panic!("small answer collection should stay inline")
    };
    let Some(artisan_api::QuestionAnswer::Choices {
        ids: artisan_api::Collection::Stored(ids),
    }) = &answers[0]
    else {
        panic!("many choices must use an indexed source")
    };
    assert_eq!(ids.count, 5000);
    let ordinal = conn
        .query_row(
            include_str!("ordinal_by_key.sql"),
            params![ids.source.id.as_str(), "id-4999"],
            |row| row.get::<_, u64>(0),
        )
        .unwrap();
    assert_eq!(ordinal, 4999);
    let page = range::<String>(
        &conn,
        &ids.source.id,
        CollectionQuery {
            offset: ordinal,
            limit: Some(1),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(page.records, ["id-4999"]);
    let mut kind = artisan_api::ItemKind::Question {
        blocking: false,
        answer_text: None,
        questions: vec![].into(),
        answers: Some(vec![None; 5000].into()),
    };
    normalize_item(&stamped(&conn), &mut kind).unwrap();
    let artisan_api::ItemKind::Question {
        answers: Some(artisan_api::Collection::Stored(answers)),
        ..
    } = kind
    else {
        panic!("large saved answer arrays must use a source")
    };
    assert_eq!(answers.count, 5000);
    let page = range::<Option<artisan_api::QuestionAnswer>>(
        &conn,
        &answers.source.id,
        CollectionQuery {
            offset: 4999,
            limit: Some(1),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(page.records, vec![None]);
}
#[test]
fn answer_replay_checks_order_and_still_reports_damage_after_a_mismatch() {
    use artisan_api::{Collection, QuestionAnswer};
    let conn = database();
    let ids = (0..5000).map(|n| format!("option-{n}")).collect::<Vec<_>>();
    let reference = store(&stamped(&conn), &ids, &BTreeSet::new(), 0, 0).unwrap();
    let saved: Collection<_> = vec![
        Some(QuestionAnswer::Choices {
            ids: Collection::Stored(reference.clone()),
        }),
        None,
    ]
    .into();
    let mut submitted = vec![Some(QuestionAnswer::Choices { ids: ids.into() }), None];
    assert!(answers_equal(&conn, Some(&saved), &submitted).unwrap());
    let Some(QuestionAnswer::Choices {
        ids: Collection::Inline(ids),
    }) = &mut submitted[0]
    else {
        unreachable!()
    };
    ids.swap(63, 64);
    assert!(!answers_equal(&conn, Some(&saved), &submitted).unwrap());
    conn.execute(
        include_str!("drop_record_4999.sql"),
        [reference.source.id.as_str()],
    )
    .unwrap();
    assert!(matches!(
        answers_equal(&conn,Some(&saved),&submitted),
        Err(ContentError::Damaged {content,..}) if content==reference.source.id
    ));
}

#[test]
fn missing_final_index_record_cannot_return_a_short_successful_page() {
    let conn = database();
    let reference = store(&stamped(&conn), &steps(5000), &BTreeSet::new(), 0, 0).unwrap();
    conn.execute(
        include_str!("drop_record_4999.sql"),
        [reference.source.id.as_str()],
    )
    .unwrap();
    range::<PlanStep>(
        &conn,
        &reference.source.id,
        CollectionQuery {
            offset: 4990,
            limit: Some(64),
        },
    )
    .expect_err("a range ending on a missing record is refused");
}
#[test]
fn invalid_answers_on_later_pages_take_precedence_over_display_errors() {
    use artisan_api::{Collection, Question, QuestionAnswer};
    let conn = database();
    let questions = (0..=artisan_api::COLLECTION_RANGE_ENTRIES)
        .map(|index| Question {
            id: index.to_string(),
            header: None,
            text: format!("Prompt {index}").into(),
            multi_select: false,
            options: Vec::new().into(),
        })
        .collect::<Vec<_>>();
    let mut answers = vec![None; questions.len()];
    let saved =
        Collection::Stored(store(&stamped(&conn), &questions, &BTreeSet::new(), 0, 0).unwrap());
    let render = |index, _: &Question| {
        assert_eq!(index, 0);
        Err(ContentError::AnswerDisplayTooLarge)
    };
    assert!(matches!(
        render_answers(&conn, &saved, &answers, render),
        Err(ContentError::AnswerDisplayTooLarge)
    ));
    *answers.last_mut().unwrap() = Some(QuestionAnswer::Text { text: " ".into() });
    assert!(matches!(
        render_answers(&conn, &saved, &answers, render),
        Err(ContentError::Refused(AnswerRefused::Invalid(_)))
    ));
}

#[test]
fn stored_answers_stay_aligned_with_their_questions_across_different_page_boundaries() {
    use artisan_api::{Collection, ItemKind, Question, QuestionAnswer};
    let conn = database();
    let questions = (0..257)
        .map(|index| Question {
            id: format!("q{index}"),
            header: None,
            text: format!("Prompt {index}").into(),
            multi_select: false,
            options: Vec::new().into(),
        })
        .collect::<Vec<_>>();
    let answers = (0..257)
        .map(|index| {
            (index % 3 != 0).then(|| QuestionAnswer::Text {
                text: format!("Answer {index} 🦆"),
            })
        })
        .collect::<Vec<_>>();
    let mut kind = ItemKind::Question {
        blocking: true,
        questions: Collection::Stored(
            store(&stamped(&conn), &questions, &BTreeSet::new(), 0, 0).unwrap(),
        ),
        answers: Some(Collection::Stored(
            store(&stamped(&conn), &answers, &BTreeSet::new(), 0, 0).unwrap(),
        )),
        answer_text: None,
    };
    let displayed = derive_answer_text(&conn, &mut kind, None).unwrap().unwrap();
    let expected = (0..257)
        .map(|index| {
            let number = index + 1;
            if index % 3 == 0 {
                format!("Question {number}: You skipped this question.")
            } else {
                format!("Question {number}: Answer {index} 🦆")
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    assert_eq!(displayed.inline(), Some(expected.as_str()));
}

#[test]
fn canonical_answer_display_is_derived_once_and_free_text_stays_literal() {
    let conn = database();
    let options = (0..5000)
        .map(|index| artisan_api::QuestionOption {
            id: format!("opaque-{index}"),
            label: "Same".into(),
            description: None,
        })
        .collect::<Vec<_>>();
    let reference = store(&stamped(&conn), &options, &BTreeSet::new(), 0, 0).unwrap();
    let mut kind = artisan_api::ItemKind::Question {
        blocking: false,
        questions: vec![artisan_api::Question {
            id: "q".into(),
            header: None,
            text: "Pick".into(),
            multi_select: false,
            options: artisan_api::Collection::Stored(reference.clone()),
        }]
        .into(),
        answers: Some(
            vec![Some(artisan_api::QuestionAnswer::Choices {
                ids: vec!["opaque-4999".into()].into(),
            })]
            .into(),
        ),
        answer_text: None,
    };
    derive_answer_text(&conn, &mut kind, None).unwrap();
    let expected = TextContent::from("Same (option 5000 of 5000)");
    assert!(
        matches!(&kind,artisan_api::ItemKind::Question {answer_text:Some(text),..} if text==&expected)
    );
    let old = kind.clone();
    let artisan_api::ItemKind::Question { answer_text, .. } = &mut kind else {
        unreachable!()
    };
    *answer_text = None;
    conn.execute(
        include_str!("relabel_records.sql"),
        [reference.source.id.as_str()],
    )
    .unwrap();
    derive_answer_text(&conn, &mut kind, Some(&old)).unwrap();
    assert!(
        matches!(&kind,artisan_api::ItemKind::Question {answer_text:Some(text),..} if text==&expected)
    );
    let literal = " \n**still literal** \n";
    let mut kind = artisan_api::ItemKind::Question {
        blocking: false,
        questions: vec![artisan_api::Question {
            id: "free".into(),
            header: None,
            text: "Explain".into(),
            multi_select: false,
            options: vec![].into(),
        }]
        .into(),
        answers: Some(
            vec![Some(artisan_api::QuestionAnswer::Text {
                text: literal.into(),
            })]
            .into(),
        ),
        answer_text: None,
    };
    derive_answer_text(&conn, &mut kind, None).unwrap();
    assert!(
        matches!(&kind,artisan_api::ItemKind::Question {answer_text:Some(text),..} if text.inline()==Some(literal))
    );
}
#[test]
fn duplicate_opaque_record_keys_roll_back_with_the_item_transaction() {
    let mut conn = database();
    {
        let tx = conn.transaction().unwrap();
        let duplicate = artisan_api::QuestionOption {
            id: "same".into(),
            label: "Choice".into(),
            description: None,
        };
        store(
            &stamped(&tx),
            &[duplicate.clone(), duplicate],
            &BTreeSet::new(),
            0,
            0,
        )
        .expect_err("duplicate option ids are refused");
    }
    assert_eq!(
        conn.query_row(include_str!("content_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        conn.query_row(include_str!("record_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
}

fn stamped(conn: &Connection) -> crate::content::Stamped<'_> {
    crate::content::Stamped {
        conn,
        now: artisan_api::now(),
    }
}
