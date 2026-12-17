use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_avf_audio::{
    AVAudioApplication, AVAudioSession, AVAudioSessionCategoryOptions,
    AVAudioSessionCategoryPlayAndRecord, AVAudioSessionCategoryPlayback,
};

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("set the audio session up for {purpose}: {message}")]
    Configure {
        purpose: &'static str,
        message: String,
    },
    #[error("activate the audio session for {purpose}: {message}")]
    Activate {
        purpose: &'static str,
        message: String,
    },
    #[error("wait for the microphone permission")]
    Unanswered(#[source] std::sync::mpsc::RecvError),
    #[error("microphone access is turned off for this app")]
    MicrophoneDenied,
}

pub fn play() -> Result<(), SessionError> {
    let session = unsafe { AVAudioSession::sharedInstance() };
    let recording = unsafe { AVAudioSessionCategoryPlayAndRecord }
        .expect("invariant: iOS names the recording category");
    if &*unsafe { session.category() } == recording {
        return Ok(());
    }
    let purpose = "playback";
    let category = unsafe { AVAudioSessionCategoryPlayback }
        .expect("invariant: iOS names the playback category");
    unsafe { session.setCategory_error(category) }.map_err(|error| SessionError::Configure {
        purpose,
        message: error.localizedDescription().to_string(),
    })?;
    activate(&session, purpose)
}

pub fn record() -> Result<(), SessionError> {
    let (answer, answered) = std::sync::mpsc::channel();
    let respond = RcBlock::new(move |granted: Bool| {
        if answer.send(granted.as_bool()).is_err() {
            tracing::debug!("the recording ended before the microphone permission was answered");
        }
    });
    unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&respond) };
    if !answered.recv().map_err(SessionError::Unanswered)? {
        return Err(SessionError::MicrophoneDenied);
    }
    let purpose = "recording";
    let category = unsafe { AVAudioSessionCategoryPlayAndRecord }
        .expect("invariant: iOS names the recording category");
    let session = unsafe { AVAudioSession::sharedInstance() };
    let options = AVAudioSessionCategoryOptions::DefaultToSpeaker
        | AVAudioSessionCategoryOptions::AllowBluetoothHFP;
    unsafe { session.setCategory_withOptions_error(category, options) }.map_err(|error| {
        SessionError::Configure {
            purpose,
            message: error.localizedDescription().to_string(),
        }
    })?;
    activate(&session, purpose)
}

fn activate(session: &AVAudioSession, purpose: &'static str) -> Result<(), SessionError> {
    unsafe { session.setActive_error(true) }.map_err(|error| SessionError::Activate {
        purpose,
        message: error.localizedDescription().to_string(),
    })
}
