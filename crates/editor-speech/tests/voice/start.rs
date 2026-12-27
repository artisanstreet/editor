use super::{ModelState, Phase, StartError, Test};
use std::{io::ErrorKind, sync::Arc};

#[test]
fn stopping_after_a_recognizer_fails_to_start_never_waits_for_a_missing_worker() {
    let mut microphone = Test::replay(Arc::new(|| {}));
    let result = microphone.start_recognition(|_| Err(ErrorKind::WouldBlock.into()));
    assert!(
        matches!(result, Err(StartError::Recognition(error)) if error.kind()==ErrorKind::WouldBlock)
    );
    microphone.stop();
    let reading = microphone.changed().expect("the final microphone state");
    assert!(matches!(reading.phase, Phase::Stopped), "{reading:?}");
    assert!(matches!(reading.model, ModelState::Missing));
}
