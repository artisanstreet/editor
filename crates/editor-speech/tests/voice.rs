#![cfg(not(target_arch = "wasm32"))]

use editor_speech::voice::Utterance;

#[test]
fn silence_does_not_generate_text_and_pauses_commit_each_phrase_once() {
    let mut speech = Utterance::default();
    speech.push(&vec![0.0; 16_000]);
    assert!(speech.take(false).is_none());
    speech.push(&vec![0.3; 10_000]);
    let partial = speech.take(false).expect("partial transcript");
    assert!(!partial.final_part);
    assert!(partial.samples.starts_with(&[0.0; 4_000]));
    assert!(speech.take(false).is_none());
    speech.push(&vec![0.0; 9_600]);
    let phrase = speech.take(false).expect("end of first phrase");
    assert!(phrase.final_part);
    assert!(phrase.samples.starts_with(&partial.samples));
    assert!(speech.take(true).is_none());
    speech.push(&[0.14; 1_600]);
    assert!(speech.take(false).is_none());
    let last = speech.take(true).expect("stop flushes short speech");
    assert!(last.final_part);
    assert_eq!(last.samples, vec![0.14; 1_600]);
}

#[test]
fn continuous_audio_is_bounded_and_stopping_does_not_repeat_the_last_window() {
    let mut speech = Utterance::default();
    for _ in 0..1_000 {
        speech.push(&[0.1; 320]);
    }
    let phrase = speech.take(false).expect("bounded recognition window");
    assert!(phrase.final_part);
    assert_eq!(phrase.samples.len(), 12 * 16_000);
    assert!(speech.take(true).is_none());
}

#[test]
#[ignore = "needs ARTISAN_TEST_SPEECH_MODEL and a 16 kHz float32 ARTISAN_TEST_SPEECH_CLIP saying Help me build a beautiful website"]
fn a_microphone_test_can_load_the_model_after_audio_starts_and_finalize_on_stop() {
    use editor_speech::{
        Language,
        voice::{ModelState, Phase, Test},
    };
    use std::{
        path::PathBuf,
        sync::{Arc, mpsc},
        time::{Duration, Instant},
    };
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
                        .committed
                        .to_lowercase()
                        .contains("beautiful website"),
                    "missing the spoken phrase"
                );
                assert!(reading.tentative.is_empty());
                return;
            }
        }
    }
    panic!("no final transcription");
}
