use super::*;
fn database() -> Connection {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::schema::migrate(
        &mut conn,
        &crate::schema::Upgrade::of(&crate::Environment::system()),
    )
    .unwrap();
    conn
}
fn stored(conn: &Connection, text: &str) -> ContentRef {
    let mut value = TextContent::Inline(text.to_owned());
    normalize_text(&stamped(conn), &mut value).unwrap();
    let TextContent::Stored(source) = value else {
        panic!("large payload was not externalized")
    };
    source
}
#[test]
fn ranges_reconstruct_multimegabyte_unicode_without_item_reads() {
    let conn = database();
    let text = "αβ🙂\nsource\0".repeat(800_000);
    let source = stored(&conn, &text);
    let again = stored(&conn, &text);
    assert_eq!(source, again);
    assert_eq!(
        conn.query_row(include_str!("content_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        1
    );
    let mut rebuilt = String::new();
    let mut offset = 0;
    while offset < source.bytes {
        let part = range(
            &conn,
            &source.id,
            &ContentQuery {
                offset,
                limit: Some(65536),
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(part.start, offset);
        assert!(part.text.len() <= 65536);
        assert_eq!(part.end - part.start, part.text.len() as u64);
        offset = part.end;
        rebuilt.push_str(&part.text);
    }
    assert_eq!(rebuilt, text);
    for offset in [1, 3, 5, 32767, 32768, 65535] {
        let part = range(
            &conn,
            &source.id,
            &ContentQuery {
                offset,
                limit: Some(19),
            },
        )
        .unwrap()
        .unwrap();
        assert!(part.start <= offset && offset - part.start <= 3);
        assert_eq!(
            Some(part.text.as_str()),
            text.get(usize::try_from(part.start).unwrap()..usize::try_from(part.end).unwrap())
        );
    }
    range(
        &conn,
        &source.id,
        &ContentQuery {
            offset: source.bytes + 1,
            limit: None,
        },
    )
    .expect_err("an offset past the end is refused");
    range(
        &conn,
        &source.id,
        &ContentQuery {
            offset: 0,
            limit: Some(65537),
        },
    )
    .expect_err("a limit over the range cap is refused");
}
#[test]
fn transaction_rollback_does_not_leave_chunks_and_gc_keeps_owned_sources() {
    let mut conn = database();
    {
        let tx = conn.transaction().unwrap();
        stored(&tx, &"ab".repeat(20_000));
    }
    assert_eq!(
        conn.query_row(include_str!("chunk_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
    let source = stored(&conn, &"payload".repeat(4_000));
    conn.execute(include_str!("own_by_owner.sql"), [source.id.as_str()])
        .unwrap();
    assert_eq!(collect(&conn, i64::MAX).unwrap(), 0);
    conn.execute(include_str!("disown_owner.sql"), []).unwrap();
    assert_eq!(collect(&conn, artisan_api::now()).unwrap(), 0);
    assert_eq!(
        collect(&conn, artisan_api::now() + GRACE_MILLIS + 1000).unwrap(),
        1
    );
    assert_eq!(
        conn.query_row(include_str!("chunk_rows.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
}
#[test]
fn replacing_many_links_keeps_shared_and_unchanged_sources_through_cleanup() {
    use artisan_api::{ItemId, ItemKind, PlanStep, Status, StepStatus, ThreadId};
    let conn = database();
    let sources = (0..96)
        .map(|i| stored(&conn, &format!("{i} {}", "x".repeat(16385))))
        .collect::<Vec<_>>();
    let plan = |sources: &[ContentRef]| ItemKind::Plan {
        steps: sources
            .iter()
            .map(|s| PlanStep {
                text: TextContent::Stored(s.clone()),
                status: StepStatus::Done,
            })
            .collect::<Vec<_>>()
            .into(),
        proposal: None,
        approval: None,
    };
    let mut item = Item {
        id: ItemId::new(),
        thread_id: ThreadId::new(),
        position: 1,
        seq: 1,
        run_id: None,
        parent_id: None,
        status: Status::Done,
        created_at: 1,
        updated_at: 1,
        kind: plan(&sources[..64]),
    };
    own(&conn, &item, Origin::Inserted).unwrap();
    let other = Item {
        id: ItemId::new(),
        kind: plan(&sources[..1]),
        ..item.clone()
    };
    own(&conn, &other, Origin::Inserted).unwrap();
    item.kind = plan(&sources[32..]);
    own(&conn, &item, Origin::Existing).unwrap();
    own(&conn, &item, Origin::Existing).unwrap();
    assert_eq!(collect(&conn, i64::MAX).unwrap(), 31);
    for (i, source) in sources.iter().enumerate() {
        assert_eq!(source_present(&conn, source).unwrap(), i == 0 || i >= 32);
    }
    item.kind = plan(&[]);
    own(&conn, &item, Origin::Existing).unwrap();
    assert_eq!(collect(&conn, i64::MAX).unwrap(), 64);
    assert!(source_present(&conn, &sources[0]).unwrap());
}

#[test]
fn stored_edit_counts_are_not_zeroed_when_status_changes() {
    let conn = database();
    let diff = format!(
        "--- old\n+++ new\n@@ -1,1 +1,1 @@\n{}",
        "-old\n+new\n".repeat(3000)
    );
    let expected = diff::totals(&diff);
    let source = stored(&conn, &diff);
    let tool = ToolKind::Edit {
        changes: vec![FileChange {
            path: "a".into(),
            op: artisan_api::FileOp::Modify,
            diff: Some(TextContent::Stored(source).into()),
        }]
        .into(),
    };
    assert_eq!(edit_totals(&conn, &tool).unwrap(), Some(expected));
}
#[tokio::test]
async fn stored_prefixes_keep_order_across_batches_and_report_damage_past_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::Store::open(dir.path()).unwrap();
    let sources = store
        .write(|tx| {
            std::iter::repeat_n(17_000, 17)
                .chain([1_100_000, 550_000, 550_000])
                .enumerate()
                .map(|(index, size)| {
                    store_source(&tx.stamped(), &format!("{index:02}🙂{}", "x".repeat(size)))
                })
                .collect::<Result<Vec<_>>>()
        })
        .await
        .unwrap();
    let before = store.read_count();
    let prefixes = store.stored_prefixes(sources.clone(), 4).await.unwrap();
    assert_eq!(
        prefixes,
        (0..20).map(|i| format!("{i:02}")).collect::<Vec<_>>()
    );
    assert_eq!(store.read_count() - before, 5);

    let damaged = sources[19].id.clone();
    store
        .write(move |tx| {
            tx.execute(include_str!("drop_tail_chunks.sql"), [damaged.as_str()])
                .unwrap();
            Ok::<_, StorageError>(())
        })
        .await
        .unwrap();
    let error = store.stored_prefixes(sources, 4).await.unwrap_err();
    assert!(matches!(
        *error.cause,
        ContentError::Damaged {
            damage: Damage::IncompleteRange,
            ..
        }
    ));
}

#[test]
fn a_prefix_stops_before_a_split_character_and_still_reports_a_damaged_tail() {
    let conn = database();
    let text = format!(
        "{}🙂{}",
        "a".repeat(CHUNK_BYTES - 1),
        "b".repeat(CHUNK_BYTES * 2)
    );
    let source = stored(&conn, &text);
    for limit in [
        0,
        CHUNK_BYTES - 1,
        CHUNK_BYTES,
        CHUNK_BYTES + 3,
        text.len() + 1,
    ] {
        assert_eq!(
            stored_prefix(&conn, &source, limit).unwrap(),
            text.split_at(text.floor_char_boundary(limit)).0
        );
    }
    conn.execute(include_str!("drop_tail_chunks.sql"), [source.id.as_str()])
        .unwrap();
    assert!(matches!(
        stored_prefix(&conn, &source, 4000),
        Err(ContentError::Damaged {
            damage: Damage::IncompleteRange,
            ..
        })
    ));
}

#[test]
fn full_reads_distinguish_an_empty_source_from_a_missing_source_or_missing_chunks() {
    let conn = database();
    let empty = store_source(&stamped(&conn), "").unwrap();
    assert_eq!(source_text(&conn, &empty).unwrap(), "");

    let source = ContentRef::from_text("missing text");
    assert!(matches!(
        source_text(&conn, &source),
        Err(ContentError::Missing { .. })
    ));
    conn.execute(
        include_str!("insert_inconsistent.sql"),
        params![source.id.as_str(), source.bytes],
    )
    .unwrap();
    assert!(matches!(
        source_text(&conn, &source),
        Err(ContentError::Damaged {
            damage: Damage::MissingChunk,
            ..
        })
    ));
}

#[test]
fn unknown_and_inconsistent_references_are_rejected_and_chunk_gaps_are_errors() {
    let conn = database();
    let source = stored(&conn, &"abcd".repeat(25000));
    let mut known = TextContent::Stored(source.clone());
    normalize_text(&stamped(&conn), &mut known).unwrap();
    let mut wrong_length = source.clone();
    wrong_length.bytes += 1;
    assert!(matches!(
        resolve(&conn, &TextContent::Stored(wrong_length.clone())),
        Err(ContentError::Damaged {
            damage: Damage::DescriptorMismatch,
            ..
        })
    ));
    normalize_text(&stamped(&conn), &mut TextContent::Stored(wrong_length))
        .expect_err("a reference with the wrong length is refused");
    let mut unknown = source.clone();
    unknown.id = ContentId("f".repeat(64));
    assert!(matches!(
        resolve(&conn, &TextContent::Stored(unknown.clone())),
        Err(ContentError::Missing { .. })
    ));
    normalize_text(&stamped(&conn), &mut TextContent::Stored(unknown))
        .expect_err("a reference to unknown content is refused");
    conn.execute(include_str!("drop_second_chunk.sql"), [source.id.as_str()])
        .unwrap();
    range(
        &conn,
        &source.id,
        &ContentQuery {
            offset: 0,
            limit: None,
        },
    )
    .expect_err("a range over a missing chunk is refused");
}

#[test]
fn a_false_zero_length_cannot_cache_empty_totals_for_a_nonempty_diff() {
    let conn = database();
    let source = store_source(&stamped(&conn), "-old\n+new\n").unwrap();
    let mut wrong_length = source.clone();
    wrong_length.bytes = 0;
    assert!(matches!(
        stored_diff_totals(&conn, &wrong_length),
        Err(ContentError::Damaged {
            damage: Damage::DescriptorMismatch,
            ..
        })
    ));
    assert_eq!(
        stored_diff_totals(&conn, &source).unwrap(),
        EditTotals {
            added: 1,
            removed: 1,
        }
    );
}

#[test]
fn an_empty_stored_text_requires_a_descriptor_but_no_chunks() {
    let conn = database();
    let text = TextContent::Stored(ContentRef::from_text(""));
    assert!(matches!(
        resolve(&conn, &text),
        Err(ContentError::Missing { .. })
    ));
    let source = store_source(&stamped(&conn), "").unwrap();
    assert_eq!(resolve(&conn, &text).unwrap(), "");
    assert_eq!(
        stored_diff_totals(&conn, &source).unwrap(),
        EditTotals::default()
    );
}

#[test]
fn a_missing_chunk_cannot_look_like_a_split_character() {
    let conn = database();
    let source = stored(&conn, &"a".repeat(CHUNK_BYTES + 8));
    conn.execute(include_str!("drop_second_chunk.sql"), [source.id.as_str()])
        .unwrap();
    for extra in 1..=3 {
        let query = ContentQuery {
            offset: 0,
            limit: Some(u32::try_from(CHUNK_BYTES).unwrap() + extra),
        };
        assert!(matches!(
            range(&conn, &source.id, &query),
            Err(ContentError::Damaged {
                damage: Damage::IncompleteRange,
                ..
            })
        ));
    }
}

#[test]
fn a_prefix_cannot_silently_start_at_the_next_chunk() {
    let conn = database();
    let source = ContentRef::from_text("losttail");
    conn.execute(
        include_str!("../../src/sql/content/insert.sql"),
        params![source.id.as_str(), source.bytes, source.lines, 1],
    )
    .unwrap();
    conn.execute(
        include_str!("../../src/sql/content/insert_chunk.sql"),
        params![source.id.as_str(), 4, b"tail".as_slice()],
    )
    .unwrap();
    for limit in [4, 8] {
        range(
            &conn,
            &source.id,
            &ContentQuery {
                offset: 0,
                limit: Some(limit),
            },
        )
        .expect_err("neither an empty prefix nor the later chunk can replace missing text");
    }
    let tail = range(
        &conn,
        &source.id,
        &ContentQuery {
            offset: 4,
            limit: Some(4),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(tail.text, "tail");
}

#[test]
fn damaged_chunks_neither_resolve_nor_cache_partial_edit_totals() {
    let mut conn = database();
    let source = ContentRef::from_text("+ok\n-old");
    for (start, tail, expected) in [
        (3, b"-old".as_slice(), Damage::ChunkGap),
        (5, b"old", Damage::ChunkGap),
        (4, b"", Damage::MissingChunk),
        (4, b"-\xffld", Damage::NotUtf8),
        (4, b"-ol", Damage::IncompleteRange),
        (4, b"-old\n", Damage::DescriptorMismatch),
    ] {
        let tx = conn.transaction().unwrap();
        begin_source(&stamped(&tx), &source)
            .unwrap()
            .unwrap()
            .append("+ok\n")
            .unwrap();
        tx.execute(
            include_str!("../../src/sql/content/insert_chunk.sql"),
            params![source.id.as_str(), start, tail],
        )
        .unwrap();
        for error in [
            resolve(&tx, &TextContent::Stored(source.clone())).unwrap_err(),
            stored_diff_totals(&tx, &source).unwrap_err(),
        ] {
            let ContentError::Damaged { content, damage } = error else {
                panic!("unexpected error: {error}");
            };
            assert_eq!(content, source.id);
            assert_eq!(damage, expected);
        }
        assert_eq!(
            tx.query_row(include_str!("count_diffs.sql"), [], |row| row
                .get::<_, u64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn a_full_read_rejects_extra_chunks_after_an_exact_range_boundary() {
    let conn = database();
    let diff = "+ok\n".repeat(artisan_api::CONTENT_RANGE_BYTES as usize / 4);
    let source = stored(&conn, &diff);
    conn.execute(
        include_str!("../../src/sql/content/insert_chunk.sql"),
        params![source.id.as_str(), source.bytes, b"-extra\n".as_slice()],
    )
    .unwrap();
    stored_diff_totals(&conn, &source).expect_err("totals must cover the entire stored diff");
    resolve(&conn, &TextContent::Stored(source)).expect_err("extra bytes must not be discarded");
}

#[test]
fn collection_batches_are_bounded_and_make_progress_on_a_large_source() {
    let conn = database();
    for (id, bytes) in [
        ("a", 20 * 1024 * 1024),
        ("b", 10 * 1024 * 1024),
        ("c", 10 * 1024 * 1024),
    ] {
        conn.execute(include_str!("insert_inconsistent.sql"), params![id, bytes])
            .unwrap();
    }
    assert_eq!(collect(&conn, i64::MAX).unwrap(), 1);
    assert_eq!(collect(&conn, i64::MAX).unwrap(), 1);
    assert_eq!(collect(&conn, i64::MAX).unwrap(), 1);
    assert_eq!(collect(&conn, i64::MAX).unwrap(), 0);
}

fn stamped(conn: &Connection) -> Stamped<'_> {
    Stamped {
        conn,
        now: artisan_api::now(),
    }
}
#[test]
fn a_stored_reply_is_not_scanned_as_a_diff() {
    let conn = database();
    stored(&conn, &"- prose that looks like a removal\n".repeat(4000));
    assert_eq!(
        conn.query_row(include_str!("count_diffs.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
}
#[test]
fn a_diff_first_stored_as_prose_counts_its_lines_once_an_edit_uses_it() {
    let conn = database();
    let diff = format!(
        "{}\n@@ -1,2 +1,2 @@\n{}+++ last line",
        " ".repeat(CHUNK_BYTES - 2),
        "-old🙂\n+new\n+more\n".repeat(3000)
    );
    let source = stored(&conn, &diff);
    assert_eq!(
        resolve(&conn, &TextContent::Stored(source.clone())).unwrap(),
        diff
    );
    let tool = ToolKind::Edit {
        changes: vec![FileChange {
            path: "a".into(),
            op: artisan_api::FileOp::Modify,
            diff: Some(TextContent::Stored(source).into()),
        }]
        .into(),
    };
    let expected = Some(EditTotals {
        added: 6001,
        removed: 3000,
    });
    assert_eq!(edit_totals(&conn, &tool).unwrap(), expected);
    assert_eq!(edit_totals(&conn, &tool).unwrap(), expected);
    assert_eq!(
        conn.query_row(include_str!("count_diffs.sql"), [], |row| row
            .get::<_, u64>(0))
            .unwrap(),
        1
    );
}
#[test]
#[should_panic(expected = "invariant: a stored item is never elided, item call")]
fn saving_a_transcript_row_as_an_item_crashes_before_its_missing_output_is_stored() {
    let conn = database();
    let mut row = Item {
        id: "call".into(),
        thread_id: "thread".into(),
        position: 1,
        seq: 1,
        run_id: None,
        parent_id: None,
        status: artisan_api::Status::Done,
        created_at: 0,
        updated_at: 0,
        kind: artisan_api::ItemKind::Tool {
            tool: ToolKind::WebSearch {
                query: "sqlite".into(),
            },
            title: None,
            output: Some(artisan_api::Output::from_text("ten results")),
            exit_code: None,
            approval: None,
        },
    }
    .for_transcript();
    normalize(&stamped(&conn), &mut row, None).unwrap();
}
