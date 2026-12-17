#![cfg(not(target_arch = "wasm32"))]

use editor_speech::{
    input::{CaptureError, Input, Microphone},
    voice::{Feed, Pace, Phase, Test, Utterance},
};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

#[test]
fn silence_does_not_generate_text_and_pauses_commit_each_phrase_once() {
    let mut speech = Utterance::default();
    speech.push(&vec![0.0; 16_000]);
    assert!(speech.take(false, Pace::default()).is_none());
    speech.push(&vec![0.3; 10_000]);
    let partial = speech
        .take(false, Pace::default())
        .expect("partial transcript");
    assert!(!partial.final_part);
    assert!(partial.samples.starts_with(&[0.0; 4_000]));
    assert!(speech.take(false, Pace::default()).is_none());
    speech.push(&vec![0.0; 9_600]);
    let phrase = speech
        .take(false, Pace::default())
        .expect("end of first phrase");
    assert!(phrase.final_part);
    assert!(phrase.samples.starts_with(&partial.samples));
    assert!(speech.take(true, Pace::default()).is_none());
    speech.push(&[0.14; 1_600]);
    assert!(speech.take(false, Pace::default()).is_none());
    let last = speech
        .take(true, Pace::default())
        .expect("stop flushes short speech");
    assert!(last.final_part);
    assert_eq!(last.samples, vec![0.14; 1_600]);
}

#[test]
fn speech_that_outruns_recognition_is_cut_at_quiet_moments_and_never_dropped() {
    let mut speech = Utterance::default();
    let mut spoken = Vec::new();
    for frame in 0..2_000 {
        let level = if frame % 550 == 549 { 0.01 } else { 0.1 };
        spoken.extend([level; 320]);
        speech.push(&[level; 320]);
    }
    let mut heard = Vec::new();
    let mut phrases = 0;
    while let Some(phrase) = speech.take(true, Pace::default()) {
        assert!(phrase.final_part);
        assert!(phrase.samples.len() <= 12 * 16_000);
        heard.extend(phrase.samples);
        phrases += 1;
        if phrases == 1 {
            assert_eq!(heard.len(), 549 * 320);
        }
    }
    assert!(phrases > 3);
    assert_eq!(heard, spoken);
}

#[test]
fn a_slow_model_waits_for_whole_phrases_but_one_stalled_pass_stays_live() {
    let (fast, stalled) = (Duration::from_millis(80), Duration::from_secs(4));
    let slow = Pace::after(None, stalled);
    let mut speech = Utterance::default();
    speech.push(&vec![0.3; 32_000]);
    assert!(speech.take(false, slow).is_none());
    speech.push(&vec![0.0; 9_600]);
    let phrase = speech.take(false, slow).expect("the finished phrase");
    assert!(phrase.final_part);
    assert_eq!(phrase.samples.len(), 41_600);

    let quick = Pace::after(Some(fast), stalled);
    speech.push(&vec![0.3; 8_000]);
    assert!(!speech.take(false, quick).expect("live words").final_part);
}

struct Microphones {
    test: Test,
    woken: mpsc::Receiver<()>,
    used: mpsc::Receiver<Input>,
}

impl Microphones {
    fn scripted(
        chosen: Input,
        mut attempt: impl FnMut(usize, &Input, &Feed) -> bool + Send + 'static,
    ) -> Self {
        let (wake, woken) = mpsc::channel();
        let (report, used) = mpsc::channel();
        let mut attempts = 0;
        let test = Test::capture(
            chosen,
            Arc::new(move || wake.send(()).unwrap_or_default()),
            move |input, stop, feed| {
                report.send(input.clone()).unwrap_or_default();
                attempts += 1;
                if attempt(attempts, input, feed) {
                    stop.recv()
                        .expect_err("recording ends when its test lets go");
                    Ok(())
                } else {
                    Err(CaptureError::Silent)
                }
            },
        )
        .expect("the recording thread starts");
        Self { test, woken, used }
    }

    fn until(&self, seen: impl Fn(&Phase) -> bool) -> Phase {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.woken
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("the microphone reaches the expected phase");
            if let Some(reading) = self.test.changed()
                && seen(&reading.phase)
            {
                return reading.phase;
            }
        }
    }
}

fn speak(feed: &Feed) {
    for _ in 0..4 {
        feed.push(&[0.2; 320]);
    }
}

#[test]
fn a_microphone_that_drops_out_mid_sentence_reconnects_and_keeps_listening() {
    let mut microphones = Microphones::scripted(Input::System, |attempt, _, feed| {
        if attempt != 2 {
            speak(feed);
        }
        attempt == 4
    });
    microphones.until(|phase| matches!(phase, Phase::Reconnecting(_)));
    microphones.until(|phase| matches!(phase, Phase::Listening(Microphone::Chosen)));
    let used: Vec<_> = (0..4)
        .map(|_| {
            microphones
                .used
                .recv_timeout(Duration::from_secs(20))
                .unwrap()
        })
        .collect();
    assert_eq!(used, vec![Input::System; 4]);
    microphones.test.stop();
    microphones.until(|phase| matches!(phase, Phase::Stopped));
}

#[test]
fn an_unplugged_saved_microphone_falls_back_to_the_system_one() {
    let saved = Input::from_setting(Some("unplugged"));
    let microphones = Microphones::scripted(saved.clone(), |_, input, feed| {
        let works = *input == Input::System;
        if works {
            speak(feed);
        }
        works
    });
    microphones.until(|phase| matches!(phase, Phase::Listening(Microphone::SystemDefault)));
    assert_eq!(
        microphones.used.try_iter().collect::<Vec<_>>(),
        [saved.clone(), saved, Input::System]
    );
}

#[test]
fn recording_can_be_stopped_while_no_microphone_works() {
    let mut microphones = Microphones::scripted(Input::System, |_, _, _| false);
    microphones.until(|phase| matches!(phase, Phase::Reconnecting(_)));
    microphones.test.stop();
    microphones.until(|phase| matches!(phase, Phase::Stopped));
}

#[test]
#[ignore = "needs ARTISAN_TEST_SPEECH_MODEL and a 16 kHz float32 ARTISAN_TEST_SPEECH_CLIP saying Help me build a beautiful website"]
fn a_microphone_test_can_load_the_model_after_audio_starts_and_finalize_on_stop() {
    use editor_speech::{Language, voice::ModelState};
    use std::path::PathBuf;
    let model = PathBuf::from(std::env::var_os("ARTISAN_TEST_SPEECH_MODEL").unwrap());
    let pcm = std::fs::read(std::env::var_os("ARTISAN_TEST_SPEECH_CLIP").unwrap()).unwrap();
    let samples: Vec<_> = pcm
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
        .collect();
    let (notify, ready) = mpsc::channel();
    let mut test = Test::replay(Arc::new(move || notify.send(()).unwrap()));
    let mut heard_speech = false;
    for block in samples.chunks(1_600) {
        test.feed_recording(block);
        if let Some(reading) = test.changed() {
            heard_speech |= reading.levels.iter().any(|&level| level > 0.1);
        }
    }
    assert!(heard_speech);
    test.recognize(model, Some(Language::English)).unwrap();
    test.stop();
    let deadline = Instant::now() + Duration::from_secs(90);
    for _ in 0..500 {
        ready
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if let Some(reading) = test.changed() {
            assert!(
                !matches!(reading.model, ModelState::Failed(_)),
                "{:?}",
                reading.model
            );
            if matches!(reading.phase, Phase::Stopped) {
                assert!(
                    reading
                        .spoken()
                        .to_lowercase()
                        .contains("beautiful website"),
                    "missing the spoken phrase"
                );
                assert!(reading.current.is_empty());
                return;
            }
        }
    }
    panic!("no final transcription");
}
