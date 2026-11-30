use serde::Deserialize;
use std::collections::HashMap;
use std::io::{ErrorKind, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

const PROFILE: &str = "antigravity-cli";
const TRANSCRIPT_TAIL: u64 = 256 * 1024;
const MAX_MESSAGES: usize = 256;
const MAX_MESSAGE_BYTES: u64 = 1024 * 1024;
const MAX_SURVEYED: usize = 4096;
const SURVEY_SLACK: Duration = Duration::from_secs(5);
const RECEIPTS: &str = "read.json";
const HIGH_MARK: &str = "priority=MESSAGE_PRIORITY_HIGH";
const LOW_MARK: &str = "priority=MESSAGE_PRIORITY_LOW";

#[derive(Debug, thiserror::Error)]
pub(super) enum RecordError {
    #[error("read Antigravity's record {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("decode Antigravity's record {}", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, thiserror::Error)]
pub(super) enum PendingWakeError {
    #[error("Antigravity session id {session} is not a plain id")]
    SessionId { session: String },
    #[error("list Antigravity's queued messages in {}", path.display())]
    ListMessages {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Antigravity's queued messages in {} exceed {MAX_MESSAGES}", path.display())]
    TooManyMessages { path: PathBuf },
    #[error("read Antigravity's queued wakes")]
    Record(#[source] RecordError),
    #[error("the last line of Antigravity's transcript {} is longer than {TRANSCRIPT_TAIL} bytes", path.display())]
    TranscriptLineTooLong { path: PathBuf },
}

#[derive(Debug, thiserror::Error)]
pub(super) enum SurveyError {
    #[error("Antigravity session id {session} is not a plain id")]
    SessionId { session: String },
    #[error("list Antigravity's {what} in {}", path.display())]
    List {
        what: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Antigravity's {what} in {} exceed {MAX_SURVEYED}", path.display())]
    TooMany { what: &'static str, path: PathBuf },
    #[error("read the subagents of Antigravity session {session}")]
    Record {
        session: String,
        #[source]
        source: RecordError,
    },
    #[error("Antigravity's message {} has the timestamp {timestamp:?}", path.display())]
    Timestamp {
        path: PathBuf,
        timestamp: String,
        #[source]
        source: chrono::ParseError,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Spawned {
    pub conversation: String,
    pub role: String,
    pub type_name: String,
    pub spawn_step: u64,
    pub life: Life,
    pub activity: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Life {
    Working,
    Reported { report: String },
    Killed,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubagentRecord {
    conversation_id: String,
    subagent_descriptor: Descriptor,
    state: SubagentState,
    #[serde(default)]
    spawn_step_index: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Descriptor {
    #[serde(default)]
    type_name: String,
    #[serde(default)]
    role: String,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
enum SubagentState {
    #[serde(rename = "SUBAGENT_STATE_KILLED")]
    Killed,
    #[serde(other)]
    Live,
}

#[derive(Debug, Deserialize)]
struct Letter {
    sender: String,
    timestamp: String,
    #[serde(default)]
    content: String,
}

#[derive(Debug, Deserialize)]
struct Message {
    priority: Priority,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
enum Priority {
    #[serde(rename = "MESSAGE_PRIORITY_HIGH")]
    High,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct Step {
    #[serde(rename = "type")]
    kind: StepKind,
    #[serde(default)]
    content: Option<String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum StepKind {
    SystemMessage,
    #[serde(other)]
    Other,
}

pub(super) async fn pending_wake(
    gemini_dir: &Path,
    session: &str,
) -> Result<bool, PendingWakeError> {
    if !plain_id(session) {
        return Err(PendingWakeError::SessionId {
            session: session.to_owned(),
        });
    }
    let generated = generated(gemini_dir, session);
    if unread_high_priority(&generated.join("messages")).await? {
        return Ok(true);
    }
    trailing_system_message(&generated.join("logs").join("transcript.jsonl")).await
}

async fn unread_high_priority(inbox: &Path) -> Result<bool, PendingWakeError> {
    let mut entries = match tokio::fs::read_dir(inbox).await {
        Ok(entries) => entries,
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(PendingWakeError::ListMessages {
                path: inbox.to_owned(),
                source,
            });
        }
    };
    let listed = |source| PendingWakeError::ListMessages {
        path: inbox.to_owned(),
        source,
    };
    let mut messages = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(listed)? {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        if name != RECEIPTS && entry.file_type().await.map_err(listed)?.is_file() {
            messages.push(id.to_owned());
        }
        if messages.len() > MAX_MESSAGES {
            return Err(PendingWakeError::TooManyMessages {
                path: inbox.to_owned(),
            });
        }
    }
    if messages.is_empty() {
        return Ok(false);
    }
    let receipts_path = inbox.join(RECEIPTS);
    let receipts: HashMap<String, bool> = match read_bounded(&receipts_path).await {
        Ok(bytes) => decode(&receipts_path, &bytes).map_err(PendingWakeError::Record)?,
        Err(RecordError::Read { source, .. }) if source.kind() == ErrorKind::NotFound => {
            HashMap::new()
        }
        Err(error) => return Err(PendingWakeError::Record(error)),
    };
    for id in messages {
        if receipts.get(&id) == Some(&true) {
            continue;
        }
        let path = inbox.join(format!("{id}.json"));
        let message: Message = read_record(&path).await.map_err(PendingWakeError::Record)?;
        if message.priority == Priority::High {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn trailing_system_message(path: &Path) -> Result<bool, PendingWakeError> {
    let failed = |source| {
        PendingWakeError::Record(RecordError::Read {
            path: path.to_owned(),
            source,
        })
    };
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(failed(source)),
    };
    let size = file.metadata().await.map_err(failed)?.len();
    let start = size.saturating_sub(TRANSCRIPT_TAIL);
    file.seek(SeekFrom::Start(start)).await.map_err(failed)?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).await.map_err(failed)?;
    let Some(line) = last_line(&tail, start > 0) else {
        return if start > 0 {
            Err(PendingWakeError::TranscriptLineTooLong {
                path: path.to_owned(),
            })
        } else {
            Ok(false)
        };
    };
    let step: Step = decode(path, line).map_err(PendingWakeError::Record)?;
    Ok(wakes(&step))
}

fn last_line(tail: &[u8], cut: bool) -> Option<&[u8]> {
    let trimmed = tail.trim_ascii_end();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.iter().rposition(|byte| *byte == b'\n') {
        Some(newline) => Some(&trimmed[newline + 1..]),
        None if cut => None,
        None => Some(trimmed),
    }
}

fn wakes(step: &Step) -> bool {
    step.kind == StepKind::SystemMessage
        && step
            .content
            .as_deref()
            .is_none_or(|content| content.contains(HIGH_MARK) || !content.contains(LOW_MARK))
}

async fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, RecordError> {
    decode(path, &read_bounded(path).await?)
}

async fn read_bounded(path: &Path) -> Result<Vec<u8>, RecordError> {
    let failed = |source| RecordError::Read {
        path: path.to_owned(),
        source,
    };
    let file = tokio::fs::File::open(path).await.map_err(failed)?;
    let mut bytes = Vec::new();
    file.take(MAX_MESSAGE_BYTES)
        .read_to_end(&mut bytes)
        .await
        .map_err(failed)?;
    Ok(bytes)
}

fn decode<T: serde::de::DeserializeOwned>(path: &Path, bytes: &[u8]) -> Result<T, RecordError> {
    serde_json::from_slice(bytes).map_err(|source| RecordError::Decode {
        path: path.to_owned(),
        source,
    })
}

fn plain_id(session: &str) -> bool {
    !session.is_empty()
        && session
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || char == '-')
}

fn generated(gemini_dir: &Path, session: &str) -> PathBuf {
    gemini_dir
        .join(PROFILE)
        .join("brain")
        .join(session)
        .join(".system_generated")
}

pub(super) async fn spawned_before(
    gemini_dir: &Path,
    session: &str,
) -> Result<Vec<String>, SurveyError> {
    if !plain_id(session) {
        return Err(SurveyError::SessionId {
            session: session.to_owned(),
        });
    }
    let records = generated(gemini_dir, session).join("subagents");
    let mut conversations = Vec::new();
    for path in json_files(&records, "subagents", None).await? {
        let record: SubagentRecord =
            read_record(&path)
                .await
                .map_err(|source| SurveyError::Record {
                    session: session.to_owned(),
                    source,
                })?;
        conversations.push(record.conversation_id);
    }
    Ok(conversations)
}

pub(super) async fn subagents(
    gemini_dir: &Path,
    session: &str,
    since: SystemTime,
) -> Result<Vec<Spawned>, SurveyError> {
    if !plain_id(session) {
        return Err(SurveyError::SessionId {
            session: session.to_owned(),
        });
    }
    let parent = generated(gemini_dir, session);
    let records = json_files(&parent.join("subagents"), "subagents", None).await?;
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let unreadable = |source| SurveyError::Record {
        session: session.to_owned(),
        source,
    };
    let since = since.checked_sub(SURVEY_SLACK).unwrap_or(since);
    let reports = letters(&parent.join("messages"), since, session).await?;
    let mut spawned = Vec::new();
    for path in records {
        let record: SubagentRecord = read_record(&path).await.map_err(unreadable)?;
        if !plain_id(&record.conversation_id) {
            return Err(SurveyError::SessionId {
                session: record.conversation_id,
            });
        }
        let child = generated(gemini_dir, &record.conversation_id);
        let instructed = letters(&child.join("messages"), since, session)
            .await?
            .into_iter()
            .filter(|(_, letter)| letter.sender == session)
            .map(|(at, _)| at)
            .max();
        let report = reports
            .iter()
            .filter(|(_, letter)| letter.sender == record.conversation_id)
            .max_by_key(|(at, _)| *at)
            .filter(|(at, _)| instructed.is_none_or(|instructed| *at >= instructed));
        let life = match (record.state, report) {
            (SubagentState::Killed, _) => Life::Killed,
            (SubagentState::Live, Some((_, letter))) => Life::Reported {
                report: letter.content.clone(),
            },
            (SubagentState::Live, None) => Life::Working,
        };
        let activity = size(&child.join("logs").join("transcript.jsonl")).await?;
        spawned.push(Spawned {
            conversation: record.conversation_id,
            role: record.subagent_descriptor.role,
            type_name: record.subagent_descriptor.type_name,
            spawn_step: record.spawn_step_index,
            life,
            activity,
        });
    }
    spawned.sort_by(|left, right| {
        (left.spawn_step, &left.conversation).cmp(&(right.spawn_step, &right.conversation))
    });
    Ok(spawned)
}

async fn letters(
    inbox: &Path,
    since: SystemTime,
    session: &str,
) -> Result<Vec<(chrono::DateTime<chrono::FixedOffset>, Letter)>, SurveyError> {
    let mut letters = Vec::new();
    for path in json_files(inbox, "messages", Some(since)).await? {
        let letter: Letter = read_record(&path)
            .await
            .map_err(|source| SurveyError::Record {
                session: session.to_owned(),
                source,
            })?;
        let at = chrono::DateTime::parse_from_rfc3339(&letter.timestamp).map_err(|source| {
            SurveyError::Timestamp {
                path: path.clone(),
                timestamp: letter.timestamp.clone(),
                source,
            }
        })?;
        letters.push((at, letter));
    }
    Ok(letters)
}

async fn json_files(
    dir: &Path,
    what: &'static str,
    since: Option<SystemTime>,
) -> Result<Vec<PathBuf>, SurveyError> {
    let listed = |source| SurveyError::List {
        what,
        path: dir.to_owned(),
        source,
    };
    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(entries) => entries,
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(listed(source)),
    };
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(listed)? {
        let path = entry.path();
        if entry.file_name() == RECEIPTS
            || path.extension().is_none_or(|extension| extension != "json")
        {
            continue;
        }
        let metadata = entry.metadata().await.map_err(listed)?;
        let fresh = match since {
            Some(since) => metadata.modified().map_err(listed)? >= since,
            None => true,
        };
        if metadata.is_file() && fresh {
            files.push(path);
        }
        if files.len() > MAX_SURVEYED {
            return Err(SurveyError::TooMany {
                what,
                path: dir.to_owned(),
            });
        }
    }
    Ok(files)
}

async fn size(path: &Path) -> Result<u64, SurveyError> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => Ok(metadata.len()),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(0),
        Err(source) => Err(SurveyError::List {
            what: "transcript",
            path: path.to_owned(),
            source,
        }),
    }
}
