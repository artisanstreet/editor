#![cfg(not(target_arch = "wasm32"))]

use editor_speech::input::Resampler;
use std::num::NonZeroU32;

#[test]
fn microphone_rates_preserve_duration_and_cancel_high_frequency_noise_across_callbacks() {
    for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
        let mut output = Vec::new();
        let mut sampler = Resampler::new(NonZeroU32::new(rate).unwrap());
        for _ in 0..rate {
            sampler.push(0.375, |frame| output.extend_from_slice(frame));
        }
        assert_eq!(output.len(), 16_000);
        assert!(
            output
                .iter()
                .all(|&sample| (sample - 0.375).abs() < f32::EPSILON)
        );
    }
    let mut sampler = Resampler::new(NonZeroU32::new(48_000).unwrap());
    let mut output = Vec::new();
    for sample in [1.0, -1.0, f32::NAN].into_iter().cycle().take(960) {
        sampler.push(sample, |frame| output.extend_from_slice(frame));
    }
    assert_eq!(output, vec![0.0; 320]);
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_dropped_buffer_keeps_recording_while_an_unplugged_microphone_does_not() {
    use cpal::{Error, ErrorKind};
    use editor_speech::input::ends_recording;
    assert!(!ends_recording(&Error::new(ErrorKind::Xrun)));
    assert!(!ends_recording(&Error::new(ErrorKind::DeviceChanged)));
    assert!(ends_recording(&Error::new(ErrorKind::DeviceNotAvailable)));
    assert!(ends_recording(&Error::new(ErrorKind::StreamInvalidated)));
}
