use editor_ui::text::{Editor, Mode};

#[test]
fn a_matching_first_guess_does_not_extend_an_unrelated_undo() {
    let mut editor = Editor::new("cat ", Mode::Prompt);
    editor.replace(4..4, "q");
    editor.set_selection(0..3, false);
    editor.start_dictation();
    for guess in ["cat", "dog", "dog", "doghouse"] {
        editor.dictate(guess, 0);
    }
    editor.end_dictation();
    assert_eq!(editor.text(), "doghouse q");
    assert!(editor.undo());
    assert_eq!(editor.text(), "cat q");
    assert!(editor.undo());
    assert_eq!(editor.text(), "cat ");
    assert!(editor.redo());
    assert!(editor.redo());
    assert_eq!(editor.text(), "doghouse q");
}
