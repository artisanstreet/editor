use super::*;

#[test]
fn a_phrase_that_fits_keeps_every_word() {
    assert_eq!(
        phrase_fit(&[30.0, 80.0, 120.0], 120.0, 10.0),
        PhraseFit::Whole
    );
    assert_eq!(phrase_fit(&[], 0.0, 10.0), PhraseFit::Whole);
}

#[test]
fn an_overflowing_phrase_ends_after_the_last_word_that_leaves_room_for_the_ellipsis() {
    assert_eq!(
        phrase_fit(&[30.0, 80.0, 120.0, 180.0], 125.0, 10.0),
        PhraseFit::Cut {
            words: 2,
            at: 80.0,
            end: 90.0
        },
        "the third word fits alone but not beside the ellipsis"
    );
    assert_eq!(
        phrase_fit(&[30.0, 80.0], 20.0, 10.0),
        PhraseFit::Cut {
            words: 0,
            at: 0.0,
            end: 10.0
        },
        "no word fits, so only the ellipsis remains"
    );
}

#[test]
fn a_shorter_phrase_forgets_a_cut_past_its_end() {
    let mut phrase = PhraseMotion::default();
    phrase.words("one two three four", PhraseFrame::Animated(0.0));
    phrase.fit().set(PhraseFit::Cut {
        words: 3,
        at: 90.0,
        end: 100.0,
    });
    phrase.words("one two", PhraseFrame::Animated(1.0));
    assert_eq!(
        phrase.fit().get(),
        PhraseFit::Whole,
        "the stale cut is gone"
    );
}

fn rendered_labels(words: &[PhraseWord], text: &str) -> Vec<String> {
    use aqua_text::{SharedFonts, SharedRuns};
    let typography = TextStyle::default();
    let view = retained_phrase_or_text(
        Some(words),
        text.to_owned(),
        typography,
        crate::ui::theme::ArtisanTheme::resolved()
            .colors
            .text
            .to_reference_text_color(),
        20.0,
        PhraseOverflow {
            fit: Rc::default(),
            refit: None,
        },
    );
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| view).unwrap();
    app.set_viewport(400.0, 100.0, 1.0);
    app.build_frame().unwrap();
    app.tree()
        .emit_semantics()
        .into_iter()
        .map(|node| node.label)
        .filter(|label| !label.trim().is_empty())
        .collect()
}

#[test]
fn filling_history_settles_the_count_before_live_updates_resume() {
    let mut phrase = PhraseMotion::default();
    phrase.words("Ran 23 commands", PhraseFrame::Settled);
    for frame in [PhraseFrame::Settled, PhraseFrame::Animated(1.0)] {
        let (words, moving) = phrase.words("Ran 32 commands", frame);
        assert!(!moving);
        assert!(
            words
                .unwrap()
                .iter()
                .all(|word| word.motion == WordMotion::Still)
        );
    }
    let (words, moving) = phrase.words("Ran 33 commands", PhraseFrame::Animated(1.1));
    assert!(moving);
    assert_eq!(
        words.unwrap()[1].motion,
        WordMotion::Roll {
            from: "32".to_owned(),
            up: true,
        }
    );
}

#[test]
fn a_rolling_phrase_reads_as_its_current_text_once() {
    let mut phrase = PhraseMotion::default();
    phrase.words("Read 19 files", PhraseFrame::Animated(0.0));
    let (words, animating) = phrase.words("Read 23 files", PhraseFrame::Animated(0.1));
    let words = words.unwrap();
    assert!(animating);
    assert!(matches!(words[1].motion, WordMotion::Roll { .. }));
    assert_eq!(
        rendered_labels(&words, "Read 23 files"),
        vec!["Read 23 files".to_owned()],
        "the reel digits, measurement copies and ellipsis stay out of the tree"
    );
}

#[test]
fn an_extending_phrase_reads_as_its_current_text_once() {
    let mut phrase = PhraseMotion::default();
    phrase.words("Searching", PhraseFrame::Animated(0.0));
    let (words, _) = phrase.words("Searching files", PhraseFrame::Animated(0.1));
    assert_eq!(
        rendered_labels(&words.unwrap(), "Searching files"),
        vec!["Searching files".to_owned()]
    );
}

#[test]
fn only_ascii_digits_split_from_the_shaped_text_around_them() {
    assert_eq!(
        segments("1مرحلة"),
        vec![Segment::Digit('1'), Segment::Run("مرحلة".to_owned())]
    );
    assert_eq!(
        segments("12नमस्ते"),
        vec![
            Segment::Digit('1'),
            Segment::Digit('2'),
            Segment::Run("नमस्ते".to_owned())
        ]
    );
    assert_eq!(
        segments("3👩\u{200d}💻s"),
        vec![
            Segment::Digit('3'),
            Segment::Run("👩\u{200d}💻s".to_owned())
        ]
    );
    assert_eq!(
        segments("4\u{20e3}5"),
        vec![Segment::Run("4\u{20e3}".to_owned()), Segment::Digit('5')],
        "a digit inside a keycap cluster stays with its mark"
    );
}

#[test]
fn a_rolling_digit_passes_every_digit_between_and_a_word_swaps_directly() {
    let cells = |from, to, up| reel_cells(&Segment::Digit(from), &Segment::Digit(to), up);
    assert_eq!(cells('8', '1', true), vec!["8", "9", "0", "1"]);
    assert_eq!(cells('1', '8', false), vec!["8", "9", "0", "1"]);
    assert_eq!(
        reel_cells(&Segment::Run("a".to_owned()), &Segment::Digit('2'), true),
        vec!["a", "2"]
    );
}

fn keyed_rect(app: &aqua::UiApp, key: &str) -> aqua_core::Rect {
    let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key));
    let tree = app.tree();
    let node = tree
        .traverse()
        .into_iter()
        .find(|id| tree.get(*id).is_some_and(|node| node.key == Some(key)))
        .unwrap();
    tree.rect(node).unwrap()
}

fn settled_line(text: &str, fit: &Rc<Cell<PhraseFit>>) -> (aqua_core::Rect, aqua_core::Rect) {
    use aqua_text::{SharedFonts, SharedRuns};
    let words: Vec<PhraseWord> = text
        .split(' ')
        .map(|word| PhraseWord {
            text: word.to_owned(),
            motion: WordMotion::Still,
        })
        .collect();
    let refits = Rc::new(Cell::new(0_u32));
    for _ in 0..4 {
        refits.set(0);
        let counter = Rc::clone(&refits);
        let phrase = retained_phrase_or_text(
            Some(&words),
            text.to_owned(),
            TextStyle::default(),
            crate::ui::theme::ArtisanTheme::resolved()
                .colors
                .text
                .to_reference_text_color(),
            20.0,
            PhraseOverflow {
                fit: Rc::clone(fit),
                refit: Some(Rc::new(move || counter.set(counter.get() + 1))),
            },
        );
        let line = Container::new()
            .style(
                Style::new()
                    .axis(Axis::Row)
                    .align(AlignItems::CENTER)
                    .width(Length::Px(300.0)),
            )
            .child(phrase)
            .child(
                Container::new()
                    .style(
                        Style::new()
                            .flex_shrink(0.0)
                            .width(Length::Px(16.0))
                            .height(Length::Px(16.0)),
                    )
                    .build()
                    .with_key("chevron"),
            )
            .build();
        let fonts = SharedFonts::new();
        crate::ui::fonts::register_bundled_fonts(&fonts);
        let mut app = aqua::UiApp::new(fonts, SharedRuns::new());
        app.mount(|_| line).unwrap();
        app.set_viewport(400.0, 100.0, 1.0);
        app.build_frame().unwrap();
        if refits.get() == 0 {
            return (keyed_rect(&app, "ellipsis"), keyed_rect(&app, "chevron"));
        }
    }
    panic!("the phrase never settled on a fit");
}

#[test]
fn a_cut_phrase_keeps_its_chevron_beside_the_ellipsis() {
    let fit = Rc::default();
    let (ellipsis, chevron) = settled_line(
        "Took 4 actions in Artisan Editor, ran 6 commands, searched the web, edited 2 files, viewed 2 images",
        &fit,
    );
    let PhraseFit::Cut { words, .. } = fit.get() else {
        panic!("the phrase overflows 300 px, so it is cut");
    };
    assert!(
        words > 3,
        "the cut keeps every word that fits, kept {words}"
    );
    assert!(
        (chevron.x - (ellipsis.x + ellipsis.w)).abs() < 1.0,
        "the chevron starts at the ellipsis end ({} px), not at the row edge ({} px)",
        ellipsis.x + ellipsis.w,
        chevron.x
    );
}
