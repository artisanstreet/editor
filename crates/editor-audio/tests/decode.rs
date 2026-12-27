use std::path::PathBuf;
use std::sync::Arc;

use super::*;

fn write_wav(name: &str, channels: u16, rate: u32, frames: &[i16]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("artisan-audio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join(name);
    let bytes = test_support::audio::wav(channels, rate, frames);
    std::fs::write(&path, bytes).expect("write wav");
    path
}

#[test]
fn decodes_a_stereo_wav() {
    let frames: Vec<i16> = (0..4000).flat_map(|i| [i16::MAX / 2, -(i % 100)]).collect();
    let path = write_wav("stereo.wav", 2, 8000, &frames);
    let audio = decode(&path).expect("decodes");
    assert_eq!(audio.channels, 2);
    assert_eq!(audio.rate, 8000);
    assert_eq!(audio.frames(), 4000);
    assert_eq!(audio.duration(), Duration::from_millis(500));
    assert!((audio.samples[0] - 0.5).abs() < 0.001);
    assert!((audio.samples[2 * 99 + 1] + 99.0 / 32768.0).abs() < 1e-6);
}

#[test]
fn decodes_the_same_audio_from_memory() {
    let frames: Vec<i16> = (0..800).flat_map(|i| [i16::MAX / 2, -(i % 100)]).collect();
    let path = write_wav("memory.wav", 2, 8000, &frames);
    let bytes: Arc<[u8]> = std::fs::read(&path).expect("read").into();
    let audio = decode_bytes(Path::new("from-forge/clip.wav"), bytes).expect("decodes");
    assert_eq!(audio.channels, 2);
    assert_eq!(audio.rate, 8000);
    assert_eq!(audio.frames(), 800);
    let error = decode_bytes(Path::new("clip.wav"), b"not audio".as_slice().into())
        .expect_err("text is not audio");
    assert!(
        matches!(error, OpenAudioError::Unsupported),
        "{}",
        diagnostics::chain(&error)
    );
}

#[test]
fn a_fetched_track_seeks_backwards_and_replays_after_the_last_sample() {
    let frames: Vec<i16> = (0..16_000).collect();
    let bytes = test_support::audio::wav(1, 8000, &frames);
    let mut track = StreamDecoder::bytes(bytes.into()).unwrap();
    let start = track.chunk().unwrap();
    track.seek(Duration::from_millis(1750)).unwrap();
    let last = track.chunk().unwrap();
    assert_eq!(last.len(), 2000);
    assert_eq!(last[0], 14_000.0 / 32768.0);
    assert!(track.chunk().unwrap().is_empty());
    track.seek(Duration::from_millis(500)).unwrap();
    assert_eq!(track.chunk().unwrap()[0], 4000.0 / 32768.0);
    track.seek(Duration::ZERO).unwrap();
    assert_eq!(track.chunk().unwrap(), start);
}

#[test]
fn folds_a_wide_wav_to_stereo() {
    let frames: Vec<i16> = (0..100).flat_map(|_| [1000, 0, 0, 0, 0, 0]).collect();
    let audio = decode(&write_wav("wide.wav", 6, 8000, &frames)).expect("decodes");
    assert_eq!(audio.channels, 2);
    assert_eq!(audio.frames(), 100);
    assert!(audio.samples[0] > 0.0);
    assert!(audio.samples[1].abs() < f32::EPSILON);
}

#[test]
fn rejects_a_non_audio_file() {
    let path = write_wav("notes.txt", 1, 8000, &[]);
    std::fs::write(&path, "just some notes, not audio").expect("write");
    assert_eq!(
        diagnostics::chain(&decode(&path).expect_err("fails")),
        "Unsupported audio format"
    );
}

#[test]
fn missing_files_name_the_file() {
    let error = decode(Path::new("/nonexistent/song.mp3")).expect_err("fails");
    let message = diagnostics::chain(&error);
    assert!(
        matches!(&error, OpenAudioError::Read { path, .. } if path == Path::new("/nonexistent/song.mp3")),
        "{message}"
    );
    assert!(message.starts_with("Couldn't read song.mp3: "), "{message}");
}

fn collect(mut decoder: StreamDecoder) -> Audio {
    let mut samples = Vec::new();
    loop {
        let chunk = decoder.chunk().expect("the track keeps its layout");
        if chunk.is_empty() {
            break;
        }
        samples.extend(chunk);
    }
    decoder.audio(samples)
}
fn decode(path: &Path) -> Result<Audio, OpenAudioError> {
    StreamDecoder::open(path).map(collect)
}
fn decode_bytes(_: &Path, bytes: Arc<[u8]>) -> Result<Audio, OpenAudioError> {
    StreamDecoder::bytes(bytes).map(collect)
}

mod stream_budget_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct CountingSource(Arc<AtomicUsize>);
    impl Iterator for CountingSource {
        type Item = f32;
        fn next(&mut self) -> Option<f32> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Some(0.25)
        }
    }
    impl Source for CountingSource {
        fn current_span_len(&self) -> Option<usize> {
            None
        }
        fn channels(&self) -> u16 {
            1
        }
        fn sample_rate(&self) -> u32 {
            48000
        }
        fn total_duration(&self) -> Option<Duration> {
            Some(Duration::from_secs(3600))
        }
    }
    #[test]
    fn a_long_source_decodes_only_one_bounded_chunk() {
        let reads = Arc::new(AtomicUsize::new(0));
        let mut decoder = StreamDecoder::new(CountingSource(Arc::clone(&reads))).unwrap();
        assert_eq!(reads.load(Ordering::Relaxed), 0);
        assert_eq!(decoder.duration, Some(Duration::from_secs(3600)));
        assert_eq!(decoder.chunk().unwrap().len(), CHUNK_FRAMES);
        assert_eq!(reads.load(Ordering::Relaxed), CHUNK_FRAMES);
    }
}

mod sample_boundary_tests {
    use super::*;
    #[test]
    fn decoded_nonfinite_samples_are_silent_in_each_layout() {
        for (channels, expected) in [(1, 12), (2, 12), (6, 4)] {
            let decode = |sample| {
                let mut samples = Vec::new();
                fold_to_stereo(&[sample; 12], channels, &mut samples);
                assert_eq!(samples.len(), expected, "{channels} channels at {sample}");
                samples
            };
            for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                assert!(decode(value).iter().all(|sample| *sample == 0.0));
            }
            assert!(
                decode(f32::MAX)
                    .iter()
                    .all(|sample| sample.is_finite() && sample.abs() <= 1.0)
            );
        }
    }
}
