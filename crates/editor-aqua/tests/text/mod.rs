use std::rc::Rc;

use editor_aqua::ui::text::{
    CommandOutcome, EditOutcome, Editor, Enter, ListKey, Mode, PasteOutcome, ShiftEnter, TokenRange,
};

#[test]
fn typing_groups_words_and_restores_selection() {
    let mut editor = Editor::new("", Mode::Document);
    for value in ["o", "n", "e", " ", "t", "w", "o"] {
        assert_eq!(
            editor.replace_input(None, value, None),
            EditOutcome::Changed
        );
    }
    assert!(editor.undo());
    assert_eq!(editor.text(), "one");
    assert!(editor.undo());
    assert_eq!(editor.text(), "");
    assert!(editor.redo());
    assert_eq!(editor.text(), "one");
}

#[test]
fn composition_uses_utf16_and_blocks_undo_until_unmarked() {
    let mut editor = Editor::new("a😀b", Mode::Prompt);
    assert_eq!(
        editor.replace_input(Some(1..3), "候補", Some(0..2)),
        EditOutcome::Changed
    );
    assert_eq!(editor.text(), "a候補b");
    assert_eq!(editor.marked_utf16(), Some(1..3));
    assert_eq!(editor.selected_utf16(), Some(1..3));
    assert_eq!(editor.enter(Enter::Plain), CommandOutcome::Ignored);
    assert!(!editor.undo());
    editor.unmark_text();
    assert!(editor.undo());
    assert_eq!(editor.text(), "a😀b");
    assert_eq!(
        editor.replace_input(Some(2..2), "x", None),
        EditOutcome::Unchanged
    );
}

#[test]
fn tokens_are_filtered_and_deleted_as_a_unit() {
    let mut editor = Editor::new("hi @person!", Mode::Prompt);
    editor.set_tokenizer(Some(Rc::new(|_| {
        vec![TokenRange { range: 3..10 }, TokenRange { range: 4..7 }]
    })));
    assert_eq!(editor.tokens().len(), 1);
    assert!(editor.set_selection(10..10, false));
    editor.move_horizontal(false, false, false);
    assert_eq!(editor.caret(), Some(3));
    assert_eq!(editor.delete_toward(true, false), EditOutcome::Changed);
    assert_eq!(editor.text(), "hi !");
    assert!(editor.undo());
    assert_eq!(editor.text(), "hi @person!");
}

#[test]
fn prompt_prioritizes_file_paste_and_list_keys() {
    let mut editor = Editor::new("", Mode::Prompt);
    let item = aqua_ui::input::ClipboardPaste {
        text: Some("text".into()),
        image: None,
        paths: vec!["a.txt".into()].into(),
    };
    assert!(matches!(editor.paste(&item), PasteOutcome::Files { .. }));
    assert_eq!(editor.text(), "");
    editor.set_list_open(true);
    assert_eq!(
        editor.enter(Enter::Plain),
        CommandOutcome::List(ListKey::Accept)
    );
    assert_eq!(editor.tab(), CommandOutcome::List(ListKey::Accept));
    editor.set_list_open(false);
    assert_eq!(editor.tab(), CommandOutcome::Propagate);
}

#[test]
fn editing_and_restoring_large_text_keeps_the_complete_utf8_input() {
    let mut editor = Editor::new(&"a".repeat(65535), Mode::SingleLine);
    assert_eq!(editor.replace_input(None, "é", None), EditOutcome::Changed);
    assert_eq!(editor.text().len(), 65537);
    assert!(!editor.limit_notice());
    let text = format!("{}é", "x".repeat(65535));
    editor.set_text(&text);
    assert_eq!(editor.text(), text);
    assert!(!editor.limit_notice());
}

#[test]
fn non_prompt_file_paste_matches_encoded_text_fallback() {
    let mut editor = Editor::new("", Mode::Document);
    let item = aqua_ui::input::ClipboardPaste {
        text: None,
        image: None,
        paths: vec!["one".into(), "two".into()].into(),
    };
    assert_eq!(
        editor.paste(&item),
        PasteOutcome::Edit(EditOutcome::Changed)
    );
    assert_eq!(editor.text(), "onetwo");
}

#[test]
fn word_and_paragraph_drags_extend_by_the_original_unit() {
    let mut editor = Editor::new("one two three\nlast", Mode::Document);
    editor.pointer_down(5, false, 2);
    editor.pointer_drag(1);
    let expected_end =
        if aqua_text::navigation::WordBehavior::for_conventions(aqua::keys::conventions())
            == aqua_text::navigation::WordBehavior::SkipSpaces
        {
            8
        } else {
            7
        };
    assert_eq!(editor.selection(), 0..expected_end);
    assert!(editor.selection_reversed());
    editor.pointer_up();
    editor.pointer_down(1, false, 3);
    editor.pointer_drag(15);
    assert_eq!(editor.selection(), 0..18);
    assert!(!editor.selection_reversed());
}

#[test]
fn text_service_keeps_utf16_ranges_and_selection_direction() {
    use aqua_text::input_service::{InputChange, TextInputService};

    let mut editor = Editor::new("x😀y", Mode::Prompt);
    assert!(editor.set_selection(1..5, true));
    let service: &mut dyn TextInputService = &mut editor;
    assert_eq!(service.selected_utf16_range(false), Some((1..3, true)));
    assert_eq!(service.text_for_utf16_range(1..3), Some("😀"));
    assert_eq!(service.text_for_utf16_range(1..2), None);
    assert_eq!(
        service.replace_utf16_range(None, "候", Some(0..1)),
        InputChange::Changed
    );
    assert_eq!(service.marked_utf16_range(), Some(1..2));
    assert_eq!(service.text(), "x候y");
}

#[test]
fn logical_vertical_navigation_preserves_utf16_goal_across_short_lines() {
    let mut editor = Editor::new("a😀b\nx\na😀b", Mode::Document);
    assert!(editor.set_selection(5..5, false));
    editor.move_vertical(false, false, None);
    assert_eq!(editor.caret(), Some(8));
    editor.move_vertical(false, false, None);
    assert_eq!(editor.caret(), Some(14));
}

#[test]
fn mounted_input_and_composition_edit_editor_once() {
    use aqua_core::{ImeEvent, InputEvent};
    use editor_aqua::ui::text::mount::EditorEvent;

    let (controller, mut runtime, node, events) = mounted("", Mode::Prompt, 400.0);
    runtime.handle_input(&InputEvent::TextInput { text: "a".into() });
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Update {
        clauses: Vec::new(),
        marked: "候".into(),
        cursor: Some((3, 3)),
    }));
    assert!(runtime.tree().editor_snapshot(node).unwrap().composing);
    assert_eq!(controller.state().borrow().marked_range(), Some(1..4));
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Commit { text: "候".into() }));
    assert_eq!(controller.state().borrow().text(), "a候");
    assert_eq!(runtime.tree().editor_snapshot(node).unwrap().text, "a候");
    assert_eq!(
        events
            .borrow()
            .iter()
            .filter(|event| **event == EditorEvent::Changed)
            .count(),
        2
    );
    assert!(controller.state().borrow_mut().undo());
    assert_eq!(controller.state().borrow().text(), "a");
}

#[test]
fn mounted_preedit_without_cursor_stays_provisional_until_commit() {
    use aqua_core::{ImeEvent, InputEvent};
    use editor_aqua::ui::text::mount::EditorEvent;

    let (controller, mut runtime, _, events) = mounted("", Mode::SingleLine, 400.0);
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Update {
        clauses: Vec::new(),
        marked: "候".into(),
        cursor: None,
    }));
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Update {
        clauses: Vec::new(),
        marked: "候補".into(),
        cursor: None,
    }));
    assert_eq!(controller.state().borrow().text(), "候補");
    assert_eq!(controller.state().borrow().marked_range(), Some(0..6));
    runtime.handle_input(&key(aqua_core::NamedKey::Enter, aqua_core::Modifiers::NONE));
    runtime.handle_input(&key(
        aqua_core::NamedKey::Enter,
        aqua_core::Modifiers::SHIFT,
    ));
    assert!(!events.borrow().contains(&EditorEvent::Submitted));
    assert_eq!(controller.state().borrow().text(), "候補");
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Commit {
        text: "候補".into(),
    }));
    assert_eq!(controller.state().borrow().marked_range(), None);
    runtime.handle_input(&key(aqua_core::NamedKey::Enter, aqua_core::Modifiers::NONE));
    assert!(events.borrow().contains(&EditorEvent::Submitted));
}

#[test]
fn mounted_composition_cancel_restores_the_text_it_replaced() {
    use aqua_core::{ImeEvent, InputEvent};

    let (controller, mut runtime, node, _) = mounted("abcd", Mode::Prompt, 400.0);
    controller.state().borrow_mut().set_selection(1..3, true);
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Start));
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Update {
        clauses: Vec::new(),
        marked: "候".into(),
        cursor: Some((3, 3)),
    }));
    assert_eq!(controller.state().borrow().text(), "a候d");
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Cancel));
    let state = controller.state();
    let state = state.borrow();
    assert_eq!(state.text(), "abcd");
    assert_eq!(state.selection(), 1..3);
    assert!(state.selection_reversed());
    assert_eq!(state.marked_range(), None);
    drop(state);
    assert_eq!(runtime.tree().editor_snapshot(node).unwrap().text, "abcd");
    assert!(!controller.state().borrow_mut().undo());
}

#[test]
fn committed_composition_undoes_to_the_text_before_it() {
    let mut editor = Editor::new("ab", Mode::Prompt);
    editor.replace_input(None, "k", Some(1..1));
    editor.replace_input(None, "か", Some(1..1));
    editor.replace_input(None, "漢", None);
    assert_eq!(editor.text(), "ab漢");
    assert!(editor.undo());
    assert_eq!(editor.text(), "ab");
    assert!(!editor.undo());
}

#[test]
fn shift_enter_during_composition_keeps_the_preedit() {
    let mut editor = Editor::new("", Mode::Prompt);
    editor.replace_input(None, "候", Some(1..1));
    assert_eq!(editor.enter(Enter::Shift), CommandOutcome::Ignored);
    assert_eq!(editor.text(), "候");
    assert_eq!(editor.marked_range(), Some(0..3));
}

#[test]
fn mounted_native_reconversion_and_selection_edit_the_editor() {
    use aqua_core::InputEvent;
    use editor_aqua::ui::text::mount::EditorEvent;

    let (controller, mut runtime, node, events) = mounted("漢字です", Mode::Prompt, 400.0);
    runtime.handle_input(&InputEvent::ImeSelect {
        start: 0,
        end: 2,
        reversed: true,
    });
    assert_eq!(controller.state().borrow().selection(), 0..6);
    assert!(controller.state().borrow().selection_reversed());
    runtime.handle_input(&InputEvent::ImeReplace {
        start: 0,
        end: 2,
        text: "感じ".into(),
    });
    assert_eq!(controller.state().borrow().text(), "感じです");
    assert_eq!(
        runtime.tree().editor_snapshot(node).unwrap().text,
        "感じです"
    );
    assert!(events.borrow().contains(&EditorEvent::Changed));
    assert!(controller.state().borrow_mut().undo());
    assert_eq!(controller.state().borrow().text(), "漢字です");
}

#[test]
fn native_replacement_beside_a_composition_survives_cancel() {
    let mut editor = Editor::new("ab", Mode::Prompt);
    editor.set_selection(2..2, false);
    editor.replace_input(None, "候", Some(1..1));
    assert_eq!(editor.replace_utf16(0..1, "xy"), EditOutcome::Changed);
    assert_eq!(editor.text(), "xyb候");
    assert_eq!(editor.marked_range(), Some(3..6));
    assert_eq!(editor.cancel_composition(), EditOutcome::Changed);
    assert_eq!(editor.text(), "xyb");
    assert_eq!(editor.selection(), 3..3);
}

#[test]
fn text_inserted_right_after_a_composition_survives_its_update_commit_and_cancel() {
    use aqua_core::{ImeEvent, InputEvent};

    let compose = |marked: &str| {
        InputEvent::Ime(ImeEvent::Update {
            clauses: Vec::new(),
            marked: marked.into(),
            cursor: Some((marked.len(), marked.len())),
        })
    };
    let insert_after = InputEvent::ImeReplace {
        start: 1,
        end: 1,
        text: "X".into(),
    };

    let (controller, mut runtime, _, _) = mounted("", Mode::Prompt, 400.0);
    runtime.handle_input(&compose("候"));
    runtime.handle_input(&insert_after);
    assert_eq!(controller.state().borrow().text(), "候X");
    runtime.handle_input(&compose("候補"));
    assert_eq!(
        controller.state().borrow().text(),
        "候補X",
        "updating the composition keeps the text typed after it"
    );
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Commit {
        text: "候補".into(),
    }));
    assert_eq!(controller.state().borrow().text(), "候補X");

    let (controller, mut runtime, _, _) = mounted("", Mode::Prompt, 400.0);
    runtime.handle_input(&compose("候"));
    runtime.handle_input(&insert_after);
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Commit {
        text: "候補".into(),
    }));
    assert_eq!(
        controller.state().borrow().text(),
        "候補X",
        "committing the composition keeps the text typed after it"
    );

    let (controller, mut runtime, _, _) = mounted("", Mode::Prompt, 400.0);
    runtime.handle_input(&compose("候"));
    runtime.handle_input(&insert_after);
    runtime.handle_input(&InputEvent::Ime(ImeEvent::Cancel));
    assert_eq!(
        controller.state().borrow().text(),
        "X",
        "cancelling the composition keeps the text typed after it"
    );
}

#[test]
fn mounted_accessibility_value_edits_the_editor() {
    use aqua::RuntimeInput;
    use aqua_protocol::{A11yAction, A11yActionData};
    use editor_aqua::ui::text::mount::EditorEvent;

    let (controller, mut runtime, node, events) = mounted("draft", Mode::Prompt, 400.0);
    runtime.drive(RuntimeInput::Access(aqua_protocol::A11yActionRequest {
        node,
        action: A11yAction::SetValue,
        data: A11yActionData::Value("spoken".into()),
    }));
    assert_eq!(controller.state().borrow().text(), "spoken");
    controller.state().borrow_mut().set_selection(0..5, false);
    runtime.drive(RuntimeInput::Access(aqua_protocol::A11yActionRequest {
        node,
        action: A11yAction::ReplaceSelectedText,
        data: A11yActionData::Value("broke".into()),
    }));
    assert_eq!(controller.state().borrow().text(), "broken");
    assert!(events.borrow().contains(&EditorEvent::Changed));
}

#[test]
fn mounted_tab_leaves_a_single_line_field() {
    use aqua_core::{InputEvent, Modifiers, NamedKey};
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let first = EditorController::new(Editor::new("me@example.com", Mode::SingleLine), |_| {});
    let second = EditorController::new(Editor::new("", Mode::SingleLine), |_| {});
    let theme = ArtisanTheme::resolved();
    let mut runtime = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            aqua_ui::element::Container::new()
                .child(first.element(Mode::SingleLine, &theme, ""))
                .child(second.element(Mode::SingleLine, &theme, ""))
                .build()
        })
        .unwrap();
    runtime.set_viewport(400.0, 200.0, 1.0);
    runtime.build_frame().unwrap();
    let fields: Vec<_> = runtime
        .tree()
        .traverse()
        .into_iter()
        .filter(|node| runtime.tree().editor_snapshot(*node).is_some())
        .collect();
    runtime.tree_mut().set_focused(Some(fields[0]));
    runtime.handle_input(&InputEvent::KeyDown(aqua_core::KeyEvent {
        key: aqua_core::Key::Named(NamedKey::Tab),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    assert_eq!(runtime.tree().focused(), Some(fields[1]));
    assert_eq!(first.state().borrow().text(), "me@example.com");
}

#[test]
fn an_outlined_editor_grows_with_wrapped_text() {
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let height = |content: &str| {
        let controller = EditorController::new(Editor::new(content, Mode::Document), |_| {});
        let fonts = SharedFonts::new();
        editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
        let mut app = aqua::UiApp::new(fonts, SharedRuns::new());
        app.mount(|_| {
            aqua_ui::element::Container::column()
                .width(140.0)
                .child(controller.element_with_notice_keyed(
                    "document",
                    Mode::Document,
                    &ArtisanTheme::resolved(),
                    "",
                    false,
                    false,
                ))
                .build()
        })
        .unwrap();
        app.set_viewport(320.0, 400.0, 1.0);
        app.build_frame().unwrap();
        let leaf = app
            .tree()
            .traverse()
            .into_iter()
            .find(|node| app.tree().editor_snapshot(*node).is_some())
            .unwrap();
        app.tree().rect(leaf).unwrap().h
    };

    assert!(height(&"wrapped text ".repeat(30)) > height("short"));
}

#[test]
fn mounted_home_and_end_stop_at_soft_wrapped_line_edges() {
    use aqua_core::{Modifiers, NamedKey};

    let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
    let (controller, mut runtime, _, _) = mounted(text, Mode::Document, 160.0);
    controller
        .state()
        .borrow_mut()
        .set_selection(text.len()..text.len(), false);
    runtime.build_frame().unwrap();
    runtime.handle_input(&key(NamedKey::Home, Modifiers::NONE));
    let line_start = controller.state().borrow().caret().unwrap();
    assert!(line_start > 0, "Home left the last visual line");
    runtime.build_frame().unwrap();
    runtime.handle_input(&key(NamedKey::Left, Modifiers::NONE));
    runtime.build_frame().unwrap();
    runtime.handle_input(&key(NamedKey::Home, Modifiers::SHIFT));
    let selection = controller.state().borrow().selection();
    assert!(
        selection.start > 0,
        "Shift+Home selected past the visual line"
    );
    assert!(selection.end < line_start);
    runtime.build_frame().unwrap();
    controller.state().borrow_mut().set_selection(0..0, false);
    runtime.build_frame().unwrap();
    runtime.handle_input(&key(NamedKey::End, Modifiers::NONE));
    let line_end = controller.state().borrow().caret().unwrap();
    assert!(
        line_end < text.len(),
        "End jumped to the end of the paragraph"
    );
    assert!(line_end > 0);
}

#[test]
fn mounted_arrows_follow_visual_order_in_right_to_left_text() {
    use aqua_core::{Modifiers, NamedKey};

    let text = "שלום";
    let (controller, mut runtime, _, _) = mounted(text, Mode::Prompt, 400.0);
    controller
        .state()
        .borrow_mut()
        .set_selection(text.len()..text.len(), false);
    runtime.build_frame().unwrap();
    runtime.handle_input(&key(NamedKey::Right, Modifiers::NONE));
    assert_eq!(controller.state().borrow().caret(), Some(6));
    runtime.build_frame().unwrap();
    runtime.handle_input(&key(NamedKey::Left, Modifiers::NONE));
    assert_eq!(controller.state().borrow().caret(), Some(8));
}

#[test]
fn undo_restores_the_active_end_of_a_backward_selection() {
    let mut editor = Editor::new("abcdef", Mode::Document);
    assert!(editor.set_selection(1..3, true));
    editor.replace_input(None, "x", None);
    assert!(editor.undo());
    assert_eq!(editor.selection(), 1..3);
    assert!(editor.selection_reversed());
    editor.move_horizontal(false, false, true);
    assert_eq!(editor.selection(), 0..3);
}

#[test]
fn large_drafts_keep_graphemes_and_undo_only_the_changed_ranges() {
    let text = format!("ab{}", "e\u{301}".repeat(400_000));
    let mut editor = Editor::new(&text, Mode::Prompt);
    assert_eq!(editor.text(), text);
    editor.set_selection(0..2, true);
    assert_eq!(editor.replace_input(None, "🦀", None), EditOutcome::Changed);
    editor.replace_input(None, "a", None);
    editor.replace_input(None, "b", None);
    assert!(editor.undo());
    assert!(editor.text().starts_with("🦀e"));
    assert!(editor.undo());
    assert_eq!(editor.text(), text);
    assert_eq!(editor.selection(), 0..2);
    assert!(editor.selection_reversed());
    assert!(editor.redo());
    assert!(editor.text().starts_with("🦀e"));
    assert!(editor.redo());
    assert!(editor.text().starts_with("🦀ab"));
    editor.select_all();
    editor.replace_input(None, "short", None);
    assert!(editor.undo());
    assert!(editor.text().ends_with("e\u{301}"));
    assert!(editor.redo());
    assert_eq!(editor.text(), "short");
}

#[test]
fn undo_after_adjacent_native_edits_preserves_composition_offsets() {
    let mut editor = Editor::new("ab", Mode::Prompt);
    editor.replace_input(None, "候", Some(1..1));
    editor.replace_utf16(0..1, "word");
    editor.replace_utf16(6..6, "!");
    editor.replace_input(None, "候補", None);
    assert_eq!(editor.text(), "wordb候補!");
    for expected in ["wordb!", "wordb", "ab"] {
        assert!(editor.undo());
        assert_eq!(editor.text(), expected);
    }
    for expected in ["wordb", "wordb!", "wordb候補!"] {
        assert!(editor.redo());
        assert_eq!(editor.text(), expected);
    }
}

fn key(named: aqua_core::NamedKey, modifiers: aqua_core::Modifiers) -> aqua_core::InputEvent {
    aqua_core::InputEvent::KeyDown(aqua_core::KeyEvent {
        key: aqua_core::Key::Named(named),
        modifiers,
        repeat: false,
    })
}

fn mounted(
    text: &str,
    mode: Mode,
    width: f32,
) -> (
    editor_aqua::ui::text::mount::EditorController,
    aqua::UiApp,
    aqua_core::NodeId,
    Rc<std::cell::RefCell<Vec<editor_aqua::ui::text::mount::EditorEvent>>>,
) {
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let events = Rc::new(std::cell::RefCell::new(Vec::new()));
    let recorded = Rc::clone(&events);
    let controller = EditorController::new(Editor::new(text, mode), move |event| {
        recorded.borrow_mut().push(event);
    });
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut runtime = aqua::UiApp::new(fonts, SharedRuns::new());
    runtime
        .mount(|_| controller.element(mode, &ArtisanTheme::resolved(), ""))
        .expect("the editor mounts");
    runtime.set_viewport(width, 400.0, 1.0);
    runtime.build_frame().expect("the editor lays out");
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| runtime.tree().editor_snapshot(*node).is_some())
        .expect("the editor mounts an editable text node");
    runtime.tree_mut().set_focused(Some(node));
    (controller, runtime, node, events)
}

#[test]
fn mounted_vertical_keys_update_authoritative_selection() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};

    let (controller, mut runtime, node, _) = mounted("one\nx\nlong", Mode::Document, 400.0);
    let up = InputEvent::KeyDown(KeyEvent {
        key: Key::Named(NamedKey::Up),
        modifiers: Modifiers::NONE,
        repeat: false,
    });
    runtime.handle_input(&up);
    assert_eq!(controller.state().borrow().caret(), Some(5));
    runtime.build_frame().unwrap();
    runtime.handle_input(&up);
    assert_eq!(controller.state().borrow().caret(), Some(3));
    assert_eq!(
        runtime
            .tree()
            .editor_snapshot(node)
            .unwrap()
            .selection
            .caret,
        3
    );
}

#[test]
fn mounted_pointer_placement_changes_authoritative_selection() {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind};
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let controller = EditorController::new(Editor::new("hello", Mode::Document), |_| {});
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut runtime = aqua::UiApp::new(fonts, SharedRuns::new());
    runtime
        .mount(|_| controller.element(Mode::Document, &ArtisanTheme::resolved(), ""))
        .unwrap();
    runtime.set_viewport(400.0, 200.0, 1.0);
    runtime.build_frame().unwrap();
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| runtime.tree().editor_snapshot(*node).is_some())
        .unwrap();
    let bounds = runtime.tree().rect(node).unwrap();
    let click = |runtime: &mut aqua::UiApp, x, y| {
        let pointer = PointerEvent {
            detail: aqua_core::PointerDetail::NOT_REPORTED,
            contact: 0,
            kind: PointerKind::Mouse,
            position: Point::new(bounds.x + x, bounds.y + y),
            buttons: 1,
        };
        runtime.handle_input(&InputEvent::PointerDown(pointer, PointerButton::Primary));
        runtime.handle_input(&InputEvent::PointerUp(
            PointerEvent {
                buttons: 0,
                ..pointer
            },
            PointerButton::Primary,
        ));
    };
    click(&mut runtime, 1.0, 1.0);
    assert_eq!(controller.state().borrow().caret(), Some(5));
    click(&mut runtime, 12.0, 22.0);
    assert_eq!(controller.state().borrow().caret(), Some(0));
    assert_eq!(
        runtime
            .tree()
            .editor_snapshot(node)
            .unwrap()
            .selection
            .caret,
        0
    );
}

#[test]
fn mounted_cut_changes_authoritative_state_once_and_is_undoable() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers};

    let (controller, mut runtime, node, _) = mounted("hello", Mode::Document, 400.0);
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Char('a'),
        modifiers: Modifiers::CONTROL,
        repeat: false,
    }));
    assert_eq!(runtime.selected_text().as_deref(), Some("hello"));
    assert_eq!(runtime.cut_external_selection(), Some(true));
    assert_eq!(controller.state().borrow().text(), "");
    assert_eq!(runtime.tree().editor_snapshot(node).unwrap().text, "");
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Char('z'),
        modifiers: Modifiers::CONTROL,
        repeat: false,
    }));
    assert_eq!(controller.state().borrow().text(), "hello");
    assert_eq!(runtime.tree().editor_snapshot(node).unwrap().text, "hello");
}

#[test]
fn shared_controller_reports_selection_and_controls_disabled_state() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::{EditorController, EditorEvent};
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::cell::RefCell;

    let shared = Rc::new(RefCell::new(Editor::new("abc", Mode::Prompt)));
    let events = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&events);
    let controller = EditorController::from_shared(Rc::clone(&shared), move |event| {
        recorded.borrow_mut().push(event);
    });
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut runtime = aqua::UiApp::new(fonts, SharedRuns::new());
    runtime
        .mount(|_| controller.element(Mode::Prompt, &ArtisanTheme::resolved(), ""))
        .unwrap();
    runtime.set_viewport(400.0, 200.0, 1.0);
    runtime.build_frame().unwrap();
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| runtime.tree().editor_snapshot(*node).is_some())
        .unwrap();
    runtime.tree_mut().set_focused(Some(node));
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Named(NamedKey::Left),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    assert_eq!(shared.borrow().caret(), Some(2));
    assert!(events.borrow().contains(&EditorEvent::SelectionChanged {
        range: 2..2,
        reversed: false,
        caret: Some(2)
    }));
    assert!(controller.set_disabled(runtime.tree_mut(), node, true));
    assert!(shared.borrow().is_disabled());
    assert!(runtime.tree().is_disabled(node));
    runtime.handle_input(&InputEvent::TextInput { text: "x".into() });
    assert_eq!(shared.borrow().text(), "abc");
    assert!(controller.set_disabled(runtime.tree_mut(), node, false));
    assert!(!runtime.tree().is_disabled(node));
}

#[test]
fn styled_tokenizer_caches_each_revision_and_retains_atomic_ranges() {
    use editor_aqua::ui::text::StyledToken;
    use std::cell::Cell;

    let calls = Rc::new(Cell::new(0));
    let observed = Rc::clone(&calls);
    let mut editor = Editor::new("@person", Mode::Prompt);
    editor.set_styled_tokenizer(Some(Rc::new(move |text| {
        observed.set(observed.get() + 1);
        if text.starts_with('@') {
            vec![StyledToken {
                range: 0..text.len(),
                color: None,
                font_weight: Some(aqua_text::FontWeight::MEDIUM),
                glyph: None,
            }]
        } else {
            Vec::new()
        }
    })));
    assert_eq!(editor.tokens().len(), 1);
    assert_eq!(editor.tokens().len(), 1);
    assert_eq!(calls.get(), 1);
    assert_eq!(editor.delete_toward(false, false), EditOutcome::Changed);
    assert_eq!(editor.text(), "");
    assert_eq!(editor.tokens(), <[TokenRange; 0]>::default());
    assert_eq!(calls.get(), 2);
    assert!(editor.undo());
    assert_eq!(editor.tokens().len(), 1);
    assert_eq!(calls.get(), 3);
}

#[test]
fn token_runs_keep_text_and_preserve_sigil_cell_and_glyph() {
    use editor_aqua::ui::text::{StyledToken, tokens::compile_tokens};
    use editor_aqua::ui::theme::ArtisanTheme;

    let theme = ArtisanTheme::resolved();
    let token = StyledToken {
        range: 3..10,
        color: Some(theme.colors.mention_skill),
        font_weight: Some(aqua_text::FontWeight::MEDIUM),
        glyph: Some(editor_aqua::ui::text::TokenGlyph::Icon(
            editor_assets::AssetId::TABLER_FILE_SPARK,
        )),
    };
    let compiled = compile_tokens(
        "hi @person!",
        &aqua_text::TextStyle::default(),
        theme.colors.text,
        &[token],
        |_| 24.0,
    )
    .unwrap();
    assert_eq!(
        compiled
            .spans
            .iter()
            .map(|span| span.text.as_str())
            .collect::<String>(),
        "hi @person!"
    );
    assert_eq!(compiled.spans[1].inline_cell_width(), Some(24.0));
    assert_eq!(
        compiled.spans[1].source_color_hsla,
        Some([0.0, 0.0, 0.0, 0.0])
    );
    assert_eq!(
        compiled.spans[2].style.weight,
        aqua_text::FontWeight::MEDIUM
    );
    let source = theme.colors.mention_skill.to_reference_text_color();
    assert_eq!(
        compiled.spans[2].source_color_hsla,
        Some([
            source.hue_degrees,
            source.saturation,
            source.lightness,
            source.alpha
        ])
    );
    assert_eq!(compiled.glyphs[0].range, 3..4);
}

#[test]
fn keyed_editor_leaf_retains_focus_and_selection_across_notice_rebuild() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let controller = EditorController::new(Editor::new("abc", Mode::Prompt), |_| {});
    let theme = ArtisanTheme::resolved();
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut runtime = aqua::UiApp::new(fonts, SharedRuns::new());
    runtime
        .mount(|_| {
            controller.element_with_notice_keyed(
                "composer-prompt",
                Mode::Prompt,
                &theme,
                "",
                false,
                false,
            )
        })
        .unwrap();
    runtime.set_viewport(400.0, 200.0, 1.0);
    runtime.build_frame().unwrap();
    let scroll = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            matches!(
                runtime.tree().get(*node).map(|record| &record.kind),
                Some(aqua_ui::tree::NodeKind::Scroll(_))
            )
        })
        .unwrap();
    let leaf = runtime.tree().get(scroll).unwrap().children[0];
    runtime.tree_mut().set_focused(Some(leaf));
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Named(NamedKey::Left),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    runtime
        .refresh(vec![controller.element_with_notice_keyed(
            "composer-prompt",
            Mode::Prompt,
            &theme,
            "",
            false,
            false,
        )])
        .unwrap();
    let scroll_after = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            matches!(
                runtime.tree().get(*node).map(|record| &record.kind),
                Some(aqua_ui::tree::NodeKind::Scroll(_))
            )
        })
        .unwrap();
    assert_eq!(runtime.tree().get(scroll_after).unwrap().children[0], leaf);
    assert_eq!(runtime.tree().focused(), Some(leaf));
    assert_eq!(controller.state().borrow().caret(), Some(2));
}

#[test]
fn mounted_mentions_paint_as_glyphs_and_follow_atomic_undo() {
    use aqua_core::{DisplayItem, InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::{FontWeight, SharedFonts, SharedRuns};
    use editor_aqua::ui::text::{StyledToken, mount::EditorController};
    use editor_aqua::ui::theme::ArtisanTheme;

    let theme = ArtisanTheme::resolved();
    let controller = EditorController::new(Editor::new("@name", Mode::Prompt), |_| {});
    controller.set_tokenizer(Some(Rc::new(move |text| {
        if text == "@name" {
            vec![StyledToken {
                range: 0..5,
                color: Some(theme.colors.mention_connector),
                font_weight: Some(FontWeight::MEDIUM),
                glyph: Some(editor_aqua::ui::text::TokenGlyph::Icon(
                    editor_assets::AssetId::TABLER_FILE_SPARK,
                )),
            }]
        } else {
            Vec::new()
        }
    })));
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut runtime = aqua::UiApp::new(fonts, SharedRuns::new());
    runtime
        .mount(|_| controller.element(Mode::Prompt, &theme, ""))
        .unwrap();
    runtime.set_viewport(400.0, 200.0, 1.0);
    runtime.build_frame().unwrap();
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| runtime.tree().editor_snapshot(*node).is_some())
        .unwrap();
    runtime.tree_mut().set_focused(Some(node));
    assert_eq!(
        runtime
            .scene()
            .ordered()
            .filter(|(_, item)| matches!(item, DisplayItem::SvgMask { .. }))
            .count(),
        1
    );
    let glyph = runtime
        .scene()
        .ordered()
        .find_map(|(_, item)| {
            if let DisplayItem::SvgMask { bounds, .. } = item {
                Some(*bounds)
            } else {
                None
            }
        })
        .unwrap();
    let expected_tint = theme
        .colors
        .mention_connector
        .at(editor_aqua::ui::theme::Opacity::MentionGlyph)
        .to_reference_paint();
    assert!(runtime.scene().ordered().any(|(_, item)| matches!(item, DisplayItem::SvgMask { tint: Some(tint), .. } if *tint == expected_tint)));
    let slot = runtime.text_position_rect(node, 0).unwrap();
    assert!((glyph.x - slot.x).abs() < 0.01);
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Named(NamedKey::Backspace),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    runtime.build_frame().unwrap();
    assert_eq!(controller.state().borrow().text(), "");
    assert_eq!(
        runtime
            .scene()
            .ordered()
            .filter(|(_, item)| matches!(item, DisplayItem::SvgMask { .. }))
            .count(),
        0
    );
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Char('z'),
        modifiers: Modifiers::CONTROL,
        repeat: false,
    }));
    runtime.build_frame().unwrap();
    assert_eq!(controller.state().borrow().text(), "@name");
    assert_eq!(
        runtime
            .scene()
            .ordered()
            .filter(|(_, item)| matches!(item, DisplayItem::SvgMask { .. }))
            .count(),
        1
    );
}

#[test]
fn keyed_prompt_caps_height_and_scrolls_to_keyboard_caret() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let controller = EditorController::new(Editor::new(&"line\n".repeat(30), Mode::Prompt), |_| {});
    let theme = ArtisanTheme::resolved();
    let mut runtime = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            controller.element_with_notice_keyed("prompt", Mode::Prompt, &theme, "", false, false)
        })
        .unwrap();
    runtime.set_viewport(400.0, 400.0, 1.0);
    runtime.build_frame().unwrap();
    let scroll = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            matches!(
                runtime.tree().get(*node).map(|record| &record.kind),
                Some(aqua_ui::tree::NodeKind::Scroll(_))
            )
        })
        .unwrap();
    let leaf = runtime.tree().get(scroll).unwrap().children[0];
    assert!(runtime.tree().rect(scroll).unwrap().h <= 160.0 + 0.01);
    assert!(
        runtime.tree().content_size(scroll).unwrap().h > runtime.tree().rect(scroll).unwrap().h
    );
    runtime.tree_mut().set_focused(Some(leaf));
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Named(NamedKey::End),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    runtime.build_frame().unwrap();
    assert!(runtime.tree().scroll_offset(scroll).unwrap().y > 0.0);
}

#[test]
fn suggestion_hint_preserves_prompt_focus_and_tab_accepts_full_text() {
    use aqua_core::{
        InputEvent, Key, KeyEvent, Modifiers, NamedKey, Point, PointerButton, PointerEvent,
        PointerKind,
    };
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::tree::NodeKind;
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let controller = EditorController::new(Editor::new("", Mode::Prompt), |_| {});
    let theme = ArtisanTheme::resolved();
    let mut runtime = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    let build = || {
        controller.element_with_notice_keyed("prompt", Mode::Prompt, &theme, "Write", false, false)
    };
    runtime.mount(|_| build()).unwrap();
    runtime.set_viewport(180.0, 160.0, 1.0);
    runtime.build_frame().unwrap();
    let leaf = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| runtime.tree().editor_snapshot(*node).is_some())
        .unwrap();
    runtime.tree_mut().set_focused(Some(leaf));
    let suggestion = "This suggestion is long enough to need ellipsis";
    controller.set_suggestion(Some(suggestion.into()));
    runtime.refresh(vec![build()]).unwrap();
    runtime.build_frame().unwrap();
    assert_eq!(runtime.tree().focused(), Some(leaf));
    assert!(runtime.tree().traverse().into_iter().any(|node| matches!(&runtime.tree().get(node).unwrap().kind, NodeKind::Text(text) if text.text() == suggestion)));
    let bounds = runtime.tree().rect(leaf).unwrap();
    let pointer = PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(bounds.x + 15.0, bounds.y + 16.0),
        buttons: 1,
    };
    runtime.handle_input(&InputEvent::PointerDown(pointer, PointerButton::Primary));
    runtime.handle_input(&InputEvent::PointerUp(pointer, PointerButton::Primary));
    assert_eq!(runtime.tree().focused(), Some(leaf));
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Named(NamedKey::Tab),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    assert_eq!(controller.state().borrow().text(), suggestion);
    runtime.refresh(vec![build()]).unwrap();
    runtime.build_frame().unwrap();
    assert_eq!(runtime.tree().focused(), Some(leaf));
    assert_eq!(runtime.tree().traverse().into_iter().filter(|node| matches!(&runtime.tree().get(*node).unwrap().kind, NodeKind::Text(text) if text.text() == suggestion)).count(), 1);
}

#[test]
fn prompt_keeps_its_name_while_a_suggestion_replaces_the_placeholder() {
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let controller = EditorController::new(Editor::new("", Mode::Prompt), |_| {});
    let theme = ArtisanTheme::resolved();
    let mut runtime = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    let build = || {
        controller.element_with_notice_keyed("prompt", Mode::Prompt, &theme, "Write", false, false)
    };
    runtime.mount(|_| build()).unwrap();
    runtime.set_viewport(180.0, 160.0, 1.0);
    controller.set_suggestion(Some("Summarise the failing tests".into()));
    runtime.refresh(vec![build()]).unwrap();
    runtime.build_frame().unwrap();
    let names: Vec<String> = runtime
        .tree()
        .emit_semantics()
        .into_iter()
        .filter(|node| node.role == aqua_core::Role::TextArea)
        .map(|node| node.label)
        .collect();
    assert_eq!(names, ["Write"]);
}

#[test]
fn prompt_keeps_its_name_as_the_placeholder_rotates() {
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let controller = EditorController::new(Editor::new("", Mode::Prompt), |_| {});
    let theme = ArtisanTheme::resolved();
    let build = |placeholder: &str| {
        controller.prompt_with_scroll_key("prompt", &theme, "Message", placeholder, "prompt-scroll")
    };
    let mut runtime = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    runtime.mount(|_| build("Ask about anything")).unwrap();
    runtime.set_viewport(240.0, 160.0, 1.0);
    let mut read = Vec::new();
    for placeholder in ["Ask about anything", "Make anything"] {
        runtime.refresh(vec![build(placeholder)]).unwrap();
        runtime.build_frame().unwrap();
        read.extend(
            runtime
                .tree()
                .emit_semantics()
                .into_iter()
                .filter(|node| node.role == aqua_core::Role::TextArea)
                .map(|node| (node.label, node.description)),
        );
    }
    assert_eq!(
        read,
        [
            ("Message".to_owned(), Some("Ask about anything".to_owned())),
            ("Message".to_owned(), Some("Make anything".to_owned())),
        ]
    );
}

#[test]
fn native_text_service_queries_live_selection_and_invalidates_after_edit() {
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::cell::RefCell;

    let model = Rc::new(RefCell::new(Editor::new("abc", Mode::Document)));
    let events = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&events);
    let controller = EditorController::from_shared(Rc::clone(&model), move |event| {
        output.borrow_mut().push(event);
    });
    let theme = ArtisanTheme::resolved();
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut runtime = aqua::UiApp::new(fonts, SharedRuns::new());
    runtime
        .mount(|_| controller.element(Mode::Document, &theme, ""))
        .unwrap();
    runtime.set_viewport(400.0, 400.0, 1.0);
    runtime.build_frame().unwrap();
    let node = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| runtime.tree().editor_snapshot(*node).is_some())
        .unwrap();
    runtime.tree_mut().set_focused(Some(node));
    let service = runtime.native_text_service().unwrap();
    let at_end = service.selected_bounds().unwrap();
    model.borrow_mut().set_selection(0..0, false);
    let at_start = service.selected_bounds().unwrap();
    assert!(at_start.x < at_end.x);
    service.replace_utf16("候", Some(1..1));
    assert_eq!(model.borrow().text(), "候abc");
    assert_eq!(model.borrow().marked_utf16(), Some(0..1));
    assert!(service.selected_bounds().is_none());
    assert!(
        events
            .borrow()
            .iter()
            .any(|event| matches!(event, editor_aqua::ui::text::mount::EditorEvent::Changed))
    );
}

#[test]
fn inline_source_paints_follow_shaped_slot_and_preserve_layer_order() {
    use aqua_core::{DisplayItem, Hsla};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::Text;
    use aqua_ui::tree::{TextInlinePaint, TextInlinePaintContent};

    let color = Hsla {
        h: 0.2,
        s: 0.5,
        l: 0.4,
        a: 1.0,
    };
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut runtime = aqua::UiApp::new(fonts, SharedRuns::new());
    runtime
        .mount(|_| {
            Text::new("a\u{2003}b")
                .inline_paints(vec![TextInlinePaint {
                    bytes: 1..4,
                    content: TextInlinePaintContent::Swatch {
                        fill: color,
                        edge: color,
                        centered: true,
                    },
                }])
                .build()
        })
        .unwrap();
    runtime.set_viewport(400.0, 100.0, 1.0);
    runtime.build_frame().unwrap();
    let items: Vec<_> = runtime.scene().ordered().map(|(_, item)| item).collect();
    let text = items
        .iter()
        .position(|item| matches!(item, DisplayItem::Text { .. }))
        .unwrap();
    let fill = items
        .iter()
        .position(|item| matches!(item, DisplayItem::BackgroundPaint { .. }))
        .unwrap();
    let border = items
        .iter()
        .position(|item| matches!(item, DisplayItem::HslaBorder { .. }))
        .unwrap();
    assert!(text < fill && fill < border);
    match (items[fill], items[border]) {
        (
            DisplayItem::BackgroundPaint { bounds: a, .. },
            DisplayItem::HslaBorder {
                bounds: b, widths, ..
            },
        ) => {
            assert_eq!(a, b);
            assert!(a.w > 0.0 && a.h > 0.0);
            test_support::assert_near!(widths.left, 1.0);
        }
        _ => unreachable!(),
    }
}

#[test]
fn secondary_text_click_reports_shaped_byte_without_selecting() {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::Text;
    use aqua_ui::input::{EventPhase, InputKind, InputResponse, RoutedInput};
    use std::cell::RefCell;

    let hits = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&hits);
    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut runtime = aqua::UiApp::new(fonts, SharedRuns::new());
    runtime
        .mount(|_| {
            Text::new("hello world").selectable(true).build().on_input(
                InputKind::TextContext,
                EventPhase::Bubble,
                move |event| {
                    if let RoutedInput::TextContext { byte, .. } = &event.input {
                        recorded.borrow_mut().push(*byte);
                    }
                    InputResponse::handled()
                },
            )
        })
        .unwrap();
    runtime.set_viewport(400.0, 100.0, 1.0);
    runtime.build_frame().unwrap();
    let node = runtime.tree().root().unwrap();
    let caret = runtime.text_position_rect(node, 6).unwrap();
    let pointer = PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(caret.x + 1.0, caret.y + caret.h / 2.0),
        buttons: 2,
    };
    assert!(runtime.handle_input(&InputEvent::PointerDown(pointer, PointerButton::Secondary)));
    assert_eq!(&*hits.borrow(), &[6]);
    assert!(runtime.selected_text().is_none());
}

#[test]
fn prompt_switches_raw_placeholder_paint_to_raw_input_paint() {
    use aqua_core::{DisplayItem, InputEvent};
    use aqua_text::{SharedFonts, SharedRuns};
    use editor_aqua::ui::text::mount::EditorController;
    use editor_aqua::ui::theme::ArtisanTheme;

    let theme = ArtisanTheme::resolved();
    let controller = EditorController::new(Editor::new("", Mode::Prompt), |_| {});
    let mut runtime = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| controller.element(Mode::Prompt, &theme, "Write here"))
        .unwrap();
    runtime.set_viewport(400.0, 200.0, 1.0);
    runtime.build_frame().unwrap();
    assert!(runtime.scene().ordered().any(|(_, item)| matches!(item, DisplayItem::PushSourceHslTextColor(color) if *color == theme.colors.text_muted.to_reference_text_color())));
    let leaf = runtime
        .tree()
        .traverse()
        .into_iter()
        .find(|node| runtime.tree().editor_snapshot(*node).is_some())
        .unwrap();
    runtime.tree_mut().set_focused(Some(leaf));
    runtime.handle_input(&InputEvent::TextInput { text: "a".into() });
    runtime.build_frame().unwrap();
    assert!(runtime.scene().ordered().any(|(_, item)| matches!(item, DisplayItem::PushSourceHslTextColor(color) if *color == theme.colors.text.to_reference_text_color())));
}

#[test]
fn arrows_collapse_a_right_to_left_selection_to_its_edge_on_screen() {
    let hebrew = "שלום עולם";
    let mut editor = Editor::new(hebrew, Mode::Prompt);
    assert!(editor.set_selection(0..hebrew.len(), false));
    editor.move_horizontal(false, false, false);
    assert_eq!(
        editor.caret(),
        Some(hebrew.len()),
        "Left goes to the left edge, which is where Hebrew text ends"
    );
    assert!(editor.set_selection(0..hebrew.len(), false));
    editor.move_horizontal(true, false, false);
    assert_eq!(
        editor.caret(),
        Some(0),
        "Right goes to where Hebrew text starts"
    );

    let mixed = "Hello שלום";
    let mut editor = Editor::new(mixed, Mode::Prompt);
    assert!(editor.set_selection(6..mixed.len(), false));
    editor.move_horizontal(false, false, false);
    assert_eq!(
        editor.caret(),
        Some(mixed.len()),
        "a selection inside a Hebrew run collapses by the run's direction"
    );
    assert!(editor.set_selection(3..12, false));
    editor.move_horizontal(false, false, false);
    assert_eq!(
        editor.caret(),
        Some(3),
        "a selection spanning Latin and Hebrew collapses by the line's direction"
    );
    assert!(editor.set_selection(3..12, false));
    editor.move_horizontal(true, false, false);
    assert_eq!(editor.caret(), Some(12));
}

#[test]
fn ctrl_arrows_move_by_word_in_the_direction_shown_on_screen() {
    let hebrew = "שלום עולם";
    let mut editor = Editor::new(hebrew, Mode::Prompt);
    assert!(editor.set_selection(hebrew.len()..hebrew.len(), false));
    editor.move_horizontal(true, true, false);
    assert_eq!(
        editor.caret(),
        Some("שלום ".len()),
        "Ctrl+Right in Hebrew moves right on screen, back to the previous word"
    );
    assert!(editor.set_selection(0..0, false));
    editor.move_horizontal(false, true, false);
    assert!(
        editor.caret().is_some_and(|caret| caret > 0),
        "Ctrl+Left in Hebrew moves left on screen, on to the next word"
    );

    let arabic = "مرحبا بالعالم";
    let mut editor = Editor::new(arabic, Mode::Prompt);
    assert!(editor.set_selection(arabic.len()..arabic.len(), false));
    editor.move_horizontal(true, true, true);
    assert_eq!(
        editor.selection(),
        "مرحبا ".len()..arabic.len(),
        "Shift+Ctrl+Right in Arabic selects the word to the right on screen"
    );

    let mixed = "Hello שלום world";
    let mut editor = Editor::new(mixed, Mode::Prompt);
    assert!(editor.set_selection(mixed.len()..mixed.len(), false));
    editor.move_horizontal(false, true, false);
    assert_eq!(
        editor.caret(),
        Some("Hello שלום ".len()),
        "a left-to-right line keeps Ctrl+Left moving back a word"
    );
}

#[test]
fn source_pairs_braces_and_indents_between_them() {
    let mut editor = Editor::new("    ", Mode::Code);
    assert_eq!(editor.replace_input(None, "{", None), EditOutcome::Changed);
    assert_eq!(editor.text(), "    {}");
    assert_eq!(editor.selection(), 5..5);
    assert_eq!(
        editor.enter(Enter::Plain),
        CommandOutcome::Edit(EditOutcome::Changed)
    );
    assert_eq!(editor.text(), "    {\n        \n    }");
    assert_eq!(editor.selection(), 14..14);
    assert!(editor.undo());
    assert_eq!(editor.text(), "    {}");
    assert_eq!(
        editor.replace_input(None, "}", None),
        EditOutcome::Unchanged
    );
    assert_eq!(editor.selection(), 6..6);
}

#[test]
fn shift_enter_submits_only_when_the_field_offers_it_and_alt_enter_always_breaks_the_line() {
    let mut editor = Editor::new("one", Mode::Prompt);
    editor.enter(Enter::Shift);
    assert_eq!(editor.text(), "one\n");
    editor.set_shift_enter(ShiftEnter::Submit);
    assert_eq!(editor.enter(Enter::Shift), CommandOutcome::ShiftSubmitted);
    assert_eq!(editor.text(), "one\n");
    editor.enter(Enter::Alt);
    assert_eq!(editor.text(), "one\n\n");
    assert_eq!(editor.enter(Enter::Plain), CommandOutcome::Submitted);
}
