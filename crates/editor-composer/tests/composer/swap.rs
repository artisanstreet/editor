use super::*;

#[test]
fn changing_face_swaps_from_the_previous_icon() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    assert_eq!(
        swap.progress(now),
        None,
        "the first face appears without a swap"
    );
    swap.observe(Primary::Stop, now, false);
    let start = swap.progress(now).unwrap();
    assert_eq!((start.previous, start.progress), (Primary::Send, 0.0));
    assert!(
        swap.progress(now + DURATION / 2)
            .is_some_and(|frame| frame.progress > 0.0 && frame.progress < 1.0)
    );
    let hidden = start.incoming();
    assert_eq!(hidden.opacity, 0.0);
    assert!(hidden.scale < 1.0 && hidden.blur > 0.0);
    assert_eq!(Layer::outgoing(1.0), hidden);
    let shown = Layer::incoming(1.0);
    assert_eq!((shown.opacity, shown.scale, shown.blur), (1.0, 1.0, 0.0));
    assert_eq!(swap.progress(now + DURATION), None);
}

#[test]
fn the_same_face_does_not_restart_the_swap() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    swap.observe(Primary::Stop, now, false);
    swap.observe(Primary::Stop, now + DURATION / 2, false);
    assert!(
        swap.progress(now + DURATION / 2)
            .is_some_and(|frame| frame.progress > 0.4)
    );
}

#[test]
fn reduced_motion_swaps_instantly() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, true);
    swap.observe(Primary::Stop, now, true);
    assert_eq!(swap.progress(now), None);
}

#[test]
fn the_spinner_turns_until_its_outgoing_fade_finishes() {
    let start = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, start, false);
    swap.observe(Primary::Sending, start, false);
    let acknowledgement = start + DURATION * 2;
    assert!(swap.needs_frame(acknowledgement));
    assert_eq!(swap.progress(acknowledgement), None);
    assert!(swap.angle(Some(Primary::Sending), acknowledgement) > 0.0);

    swap.observe(Primary::Send, acknowledgement, false);
    let fading = acknowledgement + DURATION / 2;
    assert!(swap.needs_frame(fading));
    assert_eq!(swap.progress(fading).unwrap().previous, Primary::Sending);
    assert!(
        swap.angle(Some(Primary::Sending), fading)
            > swap.angle(Some(Primary::Sending), acknowledgement)
    );
    let settled = acknowledgement + DURATION;
    swap.settle(settled);
    assert!(!swap.needs_frame(settled));
    assert_eq!(swap.angle(Some(Primary::Sending), settled), 0.0);
}

#[test]
fn reduced_motion_shows_a_static_spinner_without_requesting_frames() {
    let start = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, start, true);
    swap.observe(Primary::Sending, start, true);
    assert!(!swap.needs_frame(start));
    assert_eq!(swap.angle(Some(Primary::Sending), start + DURATION), 0.0);
}

#[test]
fn a_quick_acknowledgement_reverses_the_cross_fade_without_dropping_either_icon() {
    let start = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, start, false);
    swap.observe(Primary::Sending, start, false);
    let acknowledgement = start + DURATION / 5;
    let waiting = swap.progress(acknowledgement).unwrap();
    swap.observe(Primary::Send, acknowledgement, false);
    let returning = swap.progress(acknowledgement).unwrap();
    assert_eq!(returning.incoming(), waiting.outgoing());
    assert_eq!(returning.outgoing(), waiting.incoming());
}

#[test]
fn a_send_acknowledged_before_paint_still_shows_the_spinner() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    swap.submitted();
    let painted = now + Duration::from_millis(16);
    assert_eq!(
        swap.observe(Primary::Stop, painted, false),
        Primary::Sending
    );
    let halfway = painted + DURATION;
    assert_eq!(
        swap.observe(Primary::Stop, halfway, false),
        Primary::Sending
    );
    let elapsed = painted + SEND_FEEDBACK;
    assert_eq!(swap.observe(Primary::Stop, elapsed, false), Primary::Stop);
    assert_eq!(swap.progress(elapsed).unwrap().previous, Primary::Sending);
}

#[test]
fn queued_send_requests_a_card_refresh_even_without_another_engine_event() {
    for reduced in [false, true] {
        let now = Instant::now();
        let mut swap = PrimarySwap::default();
        swap.observe(Primary::Stop, now, reduced);
        swap.submitted();
        assert_eq!(swap.observe(Primary::Stop, now, reduced), Primary::Sending);
        let deadline = now + SEND_FEEDBACK;
        assert!(!swap.feedback_elapsed(now + SEND_FEEDBACK / 2));
        swap.settle(deadline);
        assert!(swap.feedback_elapsed(deadline));
        assert_eq!(
            swap.observe(Primary::Stop, deadline, reduced),
            Primary::Stop
        );
        assert!(!swap.feedback_elapsed(deadline));
    }
}

#[test]
fn a_second_change_mid_swap_fades_the_half_shown_icon_from_where_it_was() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    swap.observe(Primary::Stop, now, false);
    let midway = now + DURATION / 3;
    let shown = swap.progress(midway).unwrap().incoming();
    assert!(shown.opacity > 0.0 && shown.opacity < 1.0);
    swap.observe(Primary::Continue, midway, false);
    let frame = swap.progress(midway).unwrap();
    assert_eq!(frame.previous, Primary::Stop);
    assert_eq!(frame.outgoing(), shown);
    assert_eq!(frame.incoming(), Layer::incoming(0.0));
    let later = swap.progress(midway + DURATION / 2).unwrap().outgoing();
    assert!(later.opacity < shown.opacity);
}

#[test]
fn the_button_fades_to_gold_for_an_interrupting_steer_and_back_to_blue_after() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    assert_eq!(swap.solar_level(now), 0.0);

    swap.observe(Primary::InterruptSteer, now, false);
    assert_eq!(swap.solar_level(now), 0.0);
    let rising = swap.solar_level(now + DURATION / 2);
    assert!(rising > 0.0 && rising < 1.0, "{rising}");
    assert_eq!(swap.solar_level(now + DURATION), 1.0);
    assert_eq!(
        Faces::at(swap.solar_level(now + DURATION)),
        Faces {
            polar: 0.0,
            solar: 1.0
        }
    );
    assert_eq!(Faces::at(rising).polar, 1.0);

    let back = now + DURATION;
    swap.observe(Primary::Send, back, false);
    assert_eq!(swap.solar_level(back), 1.0);
    let falling = swap.solar_level(back + DURATION / 2);
    assert!(falling > 0.0 && falling < 1.0, "{falling}");
    assert_eq!(swap.solar_level(back + DURATION), 0.0);
    assert!(swap.settle(back + DURATION));
    assert!(!swap.is_animating(back + DURATION));
}

#[test]
fn turning_back_mid_fade_starts_from_the_gold_already_shown() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, false);
    swap.observe(Primary::InterruptSteer, now, false);
    let halfway = now + DURATION / 2;
    let shown = swap.solar_level(halfway);
    swap.observe(Primary::Send, halfway, false);
    assert_eq!(swap.solar_level(halfway), shown);
    assert_eq!(swap.solar_level(halfway + DURATION), 0.0);
}

#[test]
fn reduced_motion_turns_the_button_gold_and_back_at_once() {
    let now = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, now, true);
    swap.observe(Primary::InterruptSteer, now, true);
    assert_eq!(swap.solar_level(now), 1.0);
    assert!(!swap.is_animating(now));
    swap.observe(Primary::Send, now, true);
    assert_eq!(swap.solar_level(now), 0.0);
}

#[test]
fn every_tool_beside_the_send_button_returns_to_light_ink_after_a_steer() {
    use aqua_text::{SharedFonts, SharedRuns};

    let start = Instant::now();
    let mut swap = PrimarySwap::default();
    swap.observe(Primary::Send, start, false);
    swap.observe(Primary::InterruptSteer, start, false);
    let gold = start + DURATION;
    let faces = Faces::at(swap.solar_level(gold));
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::row()
            .children(
                Tool::ALL
                    .map(|tool| tool_glyph(tool, faces, editor_assets::AssetId::TABLER_ARCHIVE)),
            )
            .build()
    })
    .unwrap();
    app.build_frame().unwrap();

    swap.observe(Primary::Send, gold, false);
    advance(&mut app, swap, gold + DURATION);

    let opacity = |key: &'static str| {
        let hash = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(key));
        let node = app.tree().sole_node_with_key(hash).unwrap();
        app.tree().get(node).unwrap().paint().opacity
    };
    for tool in Tool::ALL {
        assert_eq!(opacity(tool.polar_key()), Some(1.0), "{tool:?}");
        assert_eq!(opacity(tool.solar_key()), Some(0.0), "{tool:?}");
    }
}
